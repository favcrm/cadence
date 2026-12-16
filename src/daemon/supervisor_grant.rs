//! CAD-1017 / CAD-1085 r5 — the protected supervisor **grant consumer**.
//!
//! This module implements the *consumer* half of the private supervisor grant
//! protocol on top of the root owner's r5 peer proofs:
//!
//!   * **Supervisor is the server** — a private Unix listener owned by the
//!     pinned supervisor account (`cadence-supervisor`, uid 21000), separate
//!     from `cadence.sock`. The **root image-pinned installer** is the client;
//!     it may *deliver* a grant but never *ask for* one. A guest peer refuses.
//!   * **Admission is owner-measured**: the uid-21000 supervisor cannot open a
//!     root installer's `/proc/<pid>/exe` (needs `CAP_SYS_PTRACE`). It takes
//!     the actual kernel `SO_PEERCRED` pid/starttime, then asks the root owner
//!     for the signed `ChallengePeerProofV1` / `InstallerPeerProofV1` over the
//!     authenticated owner channel. The owner holds the fd, verifies root uid,
//!     stable starttime, the pinned executable digest and the enrolled
//!     generation, and signs only measured facts.
//!   * **Two non-forgeable identities**: [`ChallengePeerIdentity`] is minted
//!     only by the challenge-only proof and is accepted only by
//!     [`GrantCore::challenge`]; [`PeerIdentity`] is minted only by the
//!     prepared installer proof and is the only type [`GrantCore::install`]
//!     can use. The install consumer therefore cannot accept a correctly
//!     signed challenge-only identity.
//!   * **Two fixed actions only**: `challenge-v1` verifies the challenge-only
//!     proof, builds the exact canonical challenge from the owner-registered
//!     intent and binds it with `enroll_pending`; `install-v1` verifies the
//!     prepared proof, the root-pinned issuer signature, the exact prepared
//!     challenge, the recipient, the current owner epoch and the one-time
//!     durable consume + recheck.
//!   * **Replay/epoch**: a durable allocating intent must exist before the
//!     challenge, and a durable prepared obligation before install. The
//!     in-memory tombstone is defence-in-depth, not durable authority; a
//!     restored DB never auto-loads.
//!
//! The production factories ([`GrantCore::production_local`],
//! [`GrantListener::listen_production`]) are enabled only through this measured
//! path; a missing profile, keyring, owner channel or pin still refuses.

#![allow(dead_code)]

// `AsRawFd` is only used by the Linux cfg'd peer/exe/listener paths; guarding
// the import keeps macOS (and other unix targets) free of an unused-import
// `-D warnings` failure while Linux still gets it.
#[cfg(target_os = "linux")]
use std::os::unix::io::AsRawFd;

use crate::error::{Error, Result};
use crate::protected_runtime::proof;
use crate::protected_runtime::types::PreparedRuntime;
use crate::protected_runtime::{LocalProfile, RootOwnerClient};

// ────────────────── private reviewed constants (never caller-supplied) ────

/// The supervisor account's fixed uid — the server that owns the private
/// grant listener. Asserted as a constant bound (NSS resolution lives in the
/// topology layer); a socket owned by anyone else is never a grant channel.
pub const SUPERVISOR_UID: u32 = 21000;

/// The reviewed, image-pinned Ed25519 verifying keys for the supervisor grant
/// — `"<kid>:<base64url-x>"` pairs. The production grant core now builds its
/// keyring from the root-owned profile's `issuer_keys`; this compiled constant
/// remains the separate CAD-1113 enrolled route's input and is empty here, so
/// that route still refuses.
const SUPERVISOR_KEYRING: &[&[u8]] = &[];

/// Legacy test-only constant for the held `/proc/<pid>/exe` admission helper.
/// The production path never uses it: the root owner measures the installer.
const INSTALLER_EXE_DIGEST: Option<[u8; 32]> = None;

/// Legacy test-only generation pin for the same helper.
const INSTALLER_GENERATION_PIN: Option<&'static str> = None;

/// The private grant-listener path under the supervisor's runtime dir —
/// a *new* socket, separate from `cadence.sock`. Production resolution is
/// unavailable this batch (no provisioned path); [`GrantListener::bind_at`]
/// is the `#[cfg(test)]`-only injection used by ordinary-uid socket tests.
#[cfg(target_os = "linux")]
const PRODUCTION_GRANT_SOCK: &str = crate::protected_runtime::SUPERVISOR_GRANT_SOCKET;

/// The signature domain — a context string prepended to the signed body so a
/// grant signature can never be replayed as a board-session assertion or any
/// other Ed25519 document. Distinct, fixed, and never guest-controlled.
const GRANT_DOMAIN: &str = "cadence.supervisor-launch-grant.v1";

/// The largest grant validity window — a grant is never open-ended.
const MAX_GRANT_WINDOW_SECS: u64 = 300;

/// The largest envelope byte length accepted on the wire — bounded framing.
const MAX_ENVELOPE_BYTES: usize = 32 * 1024;

/// The absolute whole-request deadline for the grant listener — the total
/// elapsed time a peer may hold the connection while sending one request,
/// regardless of how slowly bytes trickle in. Monotonic `Instant`-based.
#[cfg(target_os = "linux")]
const REQUEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// The absolute deadline for writing one response — a peer that stops reading
/// must not hold the writer.
#[cfg(target_os = "linux")]
const RESPONSE_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

// ────────────────────── non-forgeable authority types ─────────────────────

/// The supervisor's own live process enrollment — the pid + `/proc`
/// starttime + generation of the running supervisor instance that a signed
/// grant's `recipient` binds to. Private fields; produced only by
/// `enroll_self` (production, unavailable this batch) or `capture_test`
/// (`#[cfg(test)]`-only). A caller cannot fabricate one from a literal.
#[derive(Clone, Debug)]
pub(crate) struct SupervisorEnrollment {
    pid: u32,
    starttime: u64,
    generation: String,
}

/// Mint the supervisor's own enrollment from **actual process facts** when the
/// root-owned `native-oci-agent/1` profile is present: the running pid, its
/// live `/proc` starttime, a fresh per-process 32-hex generation, the pinned
/// supervisor uid and the pinned supervisor executable digest. Absent/invalid
/// profile, a different uid or a different binary refuses (legacy profiles keep
/// the previous refusal).
pub(crate) fn enroll_self() -> Result<SupervisorEnrollment> {
    let profile = crate::protected_runtime::LocalProfile::load_production()?;
    let facts = crate::protected_runtime::local_supervisor_facts(&profile)?;
    Ok(SupervisorEnrollment {
        pid: facts.pid,
        starttime: facts.starttime,
        generation: facts.generation,
    })
}

impl SupervisorEnrollment {
    /// Bind the live supervisor enrollment from actual process facts measured
    /// by the protected runtime (pinned uid + executable + live starttime).
    fn from_facts(facts: crate::protected_runtime::SupervisorFacts) -> Self {
        Self {
            pid: facts.pid,
            starttime: facts.starttime,
            generation: facts.generation,
        }
    }

    /// `#[cfg(test)]`-only synthetic capture for unit tests — reads the test
    /// process's real `/proc` starttime but takes an arbitrary pid/generation.
    /// NOT a production authority path; `enroll_self` stays refused.
    #[cfg(test)]
    fn capture_test(pid: u32, generation: String) -> Result<Self> {
        let starttime = crate::peer::proc_starttime(pid)
            .ok_or_else(|| Error::rejected(format!("supervisor pid {pid} starttime unreadable")))?;
        Ok(Self {
            pid,
            starttime,
            generation,
        })
    }

    fn pid(&self) -> u32 {
        self.pid
    }
    fn generation(&self) -> &str {
        &self.generation
    }
}

/// The challenge-only peer identity — produced ONLY by
/// [`verify_challenge_peer_proof`] from a correctly signed owner
/// `ChallengePeerProofV1` that was bound to the actual kernel installer peer
/// and the exact allocating intent. Private fields, no construction outside
/// this module. It is deliberately a *different type* from [`PeerIdentity`] so
/// the install consumer cannot accept it even if it is correctly signed.
#[derive(Clone, Debug)]
pub(crate) struct ChallengePeerIdentity {
    allocation_id: String,
    launch_request_digest: String,
    installer_pid: u32,
    installer_starttime: u64,
    installer_exe_digest: String,
    installer_generation: String,
}

/// The prepared install peer identity — produced ONLY by
/// [`verify_installer_proof`] from a correctly signed owner
/// `InstallerPeerProofV1` bound to the exact canonical challenge digest and
/// the actual kernel installer peer. Private fields; no caller can mint one.
#[derive(Clone, Debug)]
pub(crate) struct PeerIdentity {
    installer_pid: u32,
    installer_starttime: u64,
    installer_exe_digest: String,
    installer_generation: String,
    challenge_digest: String,
}

/// Read the accepted Unix peer's kernel credentials (`SO_PEERCRED`):
/// uid + pid. Linux-only; any other target refuses.
#[cfg(target_os = "linux")]
fn peer_credentials(stream: &std::os::unix::net::UnixStream) -> Result<(u32, u32)> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 || len as usize != std::mem::size_of::<libc::ucred>() || cred.pid <= 0 {
        return Err(Error::rejected("socket peer credentials unreadable"));
    }
    Ok((cred.uid, cred.pid as u32))
}

/// The largest `/proc/<pid>/exe` the installer may be — bounded read.
#[cfg(target_os = "linux")]
const MAX_EXE_BYTES: u64 = 128 * 1024 * 1024;

/// A stable `(ino, size, mtime_ns, ctime_ns)` fingerprint of the exe fd — the
/// binary must not change under the read.
#[cfg(target_os = "linux")]
// NOTE: `st_nlink` is u64 on x86_64/most ABIs but u32 on some 32-bit/arm
// targets, and `st_uid`/`st_mode` widths also vary — keep the stability
// fingerprint to the inode/size/timestamps (the fields that must not change
// under the read). Ownership + link-count + writability are checked against
// the raw `libc::stat` in `peer_exe_digest`, not folded into the equality
// fingerprint (avoids a cross-ABI widening/cast lint trap).
#[derive(PartialEq, Eq)]
struct ExeStat {
    ino: u64,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
}
#[cfg(target_os = "linux")]
fn exe_stat(m: &libc::stat) -> ExeStat {
    ExeStat {
        ino: m.st_ino,
        size: m.st_size as u64,
        mtime_ns: (m.st_mtime as i128) * 1_000_000_000 + m.st_mtime_nsec as i128,
        ctime_ns: (m.st_ctime as i128) * 1_000_000_000 + m.st_ctime_nsec as i128,
    }
}

/// Open + measure the running peer's executable inode.
///
/// Opens `/proc/<pid>/exe` as a real fd (not `fs::read`'s unbounded path read),
/// `fstat`s it (must be a *regular* file, root-owned, not group/other-writable,
/// ≤ [`MAX_EXE_BYTES`]), hashes it from offset 0 with `pread`, and re-stats the
/// held fd afterwards — a binary that changed or fails the ownership/mode check
/// refuses. Returns the digest. The caller separately re-checks the peer's
/// live pid/starttime after this call (TOCTOU on the process itself).
#[cfg(target_os = "linux")]
pub(super) fn peer_exe_digest(pid: u32) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    use std::os::unix::io::FromRawFd;
    let path = format!("/proc/{pid}/exe");
    let cpath = std::ffi::CString::new(path.clone())
        .map_err(|_| Error::rejected("exe path not cstring"))?;
    // O_RDONLY|O_CLOEXEC — /proc/<pid>/exe resolves to the live binary inode.
    let raw = unsafe { libc::open(cpath.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC, 0) };
    if raw < 0 {
        return Err(Error::rejected(format!(
            "/proc/{pid}/exe open failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `raw` is a freshly opened owned fd.
    let file = unsafe { std::fs::File::from_raw_fd(raw) };
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut st) } != 0 {
        return Err(Error::rejected(format!(
            "/proc/{pid}/exe fstat failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    let before = exe_stat(&st);
    // Must be a regular file (not a fifo/dir/symlink), root-owned, not
    // group/other-writable, and linked — the installed helper binary's
    // custody. Read these off the raw stat (widths vary across ABIs).
    if st.st_mode & libc::S_IFMT != libc::S_IFREG {
        return Err(Error::rejected("/proc/<pid>/exe is not a regular file"));
    }
    if st.st_uid != 0 {
        return Err(Error::rejected("installer binary is not root-owned"));
    }
    if st.st_mode & 0o022 != 0 {
        return Err(Error::rejected("installer binary is group/other-writable"));
    }
    if st.st_nlink < 1 {
        return Err(Error::rejected("installer binary has zero links"));
    }
    if before.size > MAX_EXE_BYTES {
        return Err(Error::rejected(format!(
            "installer binary exceeds {MAX_EXE_BYTES} bytes"
        )));
    }
    // Hash from offset 0 with pread — no shared-offset interference, bounded.
    let mut h = Sha256::new();
    let mut off: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    while off < before.size {
        let want = std::cmp::min(buf.len() as u64, before.size - off) as usize;
        let n = unsafe {
            libc::pread(
                file.as_raw_fd(),
                buf.as_mut_ptr() as *mut libc::c_void,
                want,
                off as libc::off_t,
            )
        };
        if n <= 0 {
            return Err(Error::rejected("/proc/<pid>/exe read failed"));
        }
        h.update(&buf[..n as usize]);
        off += n as u64;
    }
    // Re-stat the held fd — the inode must not have changed under the read.
    let mut st2: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(file.as_raw_fd(), &mut st2) } != 0 {
        return Err(Error::rejected("/proc/<pid>/exe re-fstat failed"));
    }
    if exe_stat(&st2) != before {
        return Err(Error::rejected(
            "installer binary changed under read — unstable inode",
        ));
    }
    Ok(h.finalize().into())
}

/// Legacy, test-only held-FD admission helper: the uid-21000 supervisor cannot
/// actually dereference a root installer's `/proc/<pid>/exe`, so production
/// uses the owner-signed proofs above. Kept only to exercise kernel-uid and
/// pin refusals in unit tests; it never mints authority.
#[cfg(target_os = "linux")]
fn admit_installer(
    stream: &std::os::unix::net::UnixStream,
    generation_presented: &str,
    exe_pin: Option<[u8; 32]>,
    generation_pin: Option<&str>,
) -> Result<()> {
    let (uid, pid) = peer_credentials(stream)?;
    if uid != 0 {
        return Err(Error::rejected(format!(
            "grant peer uid {uid} is not root — only the image-pinned \
             installer may deliver a grant"
        )));
    }
    // Live process identity, sample 1 — before the exe hash.
    let start_a = crate::peer::proc_starttime(pid)
        .ok_or_else(|| Error::rejected(format!("peer pid {pid} starttime unreadable")))?;
    // The presented generation must equal the pinned installer generation —
    // unset pin refuses outright.
    let Some(want_gen) = generation_pin else {
        return Err(Error::rejected(
            "no installer generation pin — admission refused",
        ));
    };
    if generation_presented != want_gen {
        return Err(Error::rejected(
            "peer presented a generation that is not the pinned installer generation",
        ));
    }
    // The binary the peer is actually running must be the pinned installer —
    // root uid alone is never enough.
    let Some(want_exe) = exe_pin else {
        return Err(Error::rejected(
            "no installer exe digest pin — admission refused",
        ));
    };
    let exe = peer_exe_digest(pid)?;
    if exe != want_exe {
        return Err(Error::rejected(
            "peer binary does not match the pinned installer digest — a root \
             shell is not the installer",
        ));
    }
    // Sample 2 — the pid must still name the *same* live process after the
    // hash window (guards a die-and-reexec TOCTOU).
    let start_b = crate::peer::proc_starttime(pid)
        .ok_or_else(|| Error::rejected(format!("peer pid {pid} exited during admission")))?;
    if start_b != start_a {
        return Err(Error::rejected(
            "peer pid changed under admission — pid-reuse/exit refused",
        ));
    }
    Ok(())
}

/// Verify one signed `ChallengePeerProofV1` against the root-pinned owner key
/// and bind every field to the supervisor's own measured facts, the exact
/// allocating intent and the actual kernel installer peer. Returns the
/// challenge-only identity, usable ONLY by `GrantCore::challenge`.
#[allow(clippy::too_many_arguments)]
fn verify_challenge_peer_proof(
    profile: &LocalProfile,
    document: &serde_json::Value,
    request_nonce: &str,
    supervisor_pid: u32,
    supervisor_starttime: u64,
    supervisor_generation: &str,
    allocation_id: &str,
    launch_request_digest: &str,
    installer_pid: u32,
    installer_starttime: u64,
    owner_epoch: u64,
) -> Result<ChallengePeerIdentity> {
    let unsigned = proof::verify_proof(
        profile,
        proof::CHALLENGE_PEER_DOMAIN,
        proof::CHALLENGE_PEER_FIELDS,
        document,
    )?;
    let m = unsigned
        .as_object()
        .ok_or_else(|| Error::rejected("challenge peer proof is not an object"))?;
    if uget(m, "v")? != 1
        || sget(m, "request_nonce")? != request_nonce
        || sget(m, "workspace_id")? != profile.workspace_id()
        || uget(m, "owner_epoch")? != owner_epoch
        || sget(m, "allocation_id")? != allocation_id
        || sget(m, "launch_request_digest")? != launch_request_digest
        || uget(m, "supervisor_pid")? != u64::from(supervisor_pid)
        || uget(m, "supervisor_starttime")? != supervisor_starttime
        || sget(m, "supervisor_generation")? != supervisor_generation
        || uget(m, "installer_pid")? != u64::from(installer_pid)
        || uget(m, "installer_starttime")? != installer_starttime
        || sget(m, "installer_generation")? != profile.installer().generation.as_str()
        || sget(m, "installer_exe_digest")? != profile.installer().exe_digest.as_str()
        || sget(m, "purpose")? != "challenge_only"
        || sget(m, "key_id")? != proof::owner_key_id(profile).as_str()
    {
        return Err(Error::rejected(
            "challenge peer proof does not bind this supervisor/intent/installer",
        ));
    }
    Ok(ChallengePeerIdentity {
        allocation_id: allocation_id.to_string(),
        launch_request_digest: launch_request_digest.to_string(),
        installer_pid,
        installer_starttime,
        installer_exe_digest: profile.installer().exe_digest.clone(),
        installer_generation: profile.installer().generation.clone(),
    })
}

/// Verify one signed `InstallerPeerProofV1` against the root-pinned owner key
/// and bind every field to the exact canonical challenge, this supervisor and
/// the actual kernel installer peer.
#[allow(clippy::too_many_arguments)]
fn verify_installer_proof(
    profile: &LocalProfile,
    document: &serde_json::Value,
    request_nonce: &str,
    supervisor_pid: u32,
    supervisor_starttime: u64,
    challenge_digest: &str,
    installer_pid: u32,
    installer_starttime: u64,
    owner_epoch: u64,
) -> Result<PeerIdentity> {
    let unsigned = proof::verify_proof(
        profile,
        proof::INSTALLER_DOMAIN,
        proof::INSTALLER_FIELDS,
        document,
    )?;
    let m = unsigned
        .as_object()
        .ok_or_else(|| Error::rejected("installer peer proof is not an object"))?;
    if uget(m, "v")? != 1
        || sget(m, "request_nonce")? != request_nonce
        || sget(m, "workspace_id")? != profile.workspace_id()
        || uget(m, "owner_epoch")? != owner_epoch
        || sget(m, "challenge_digest")? != challenge_digest
        || uget(m, "supervisor_pid")? != u64::from(supervisor_pid)
        || uget(m, "supervisor_starttime")? != supervisor_starttime
        || uget(m, "installer_pid")? != u64::from(installer_pid)
        || uget(m, "installer_starttime")? != installer_starttime
        || sget(m, "installer_generation")? != profile.installer().generation.as_str()
        || sget(m, "installer_exe_digest")? != profile.installer().exe_digest.as_str()
        || sget(m, "key_id")? != proof::owner_key_id(profile).as_str()
    {
        return Err(Error::rejected(
            "installer peer proof does not bind this supervisor/challenge/installer",
        ));
    }
    Ok(PeerIdentity {
        installer_pid,
        installer_starttime,
        installer_exe_digest: profile.installer().exe_digest.clone(),
        installer_generation: profile.installer().generation.clone(),
        challenge_digest: challenge_digest.to_string(),
    })
}

/// The reviewed grant issuer keyring pinned in the root-owned profile. The
/// supervisor never invents or accepts a caller keyring.
fn profile_keyring(profile: &LocalProfile) -> Result<Vec<Vec<u8>>> {
    let mut keys = Vec::new();
    for key in profile.issuer_keys() {
        keys.push(
            format!(
                "{}:{}",
                key.kid,
                crate::protected_runtime::keys::b64(&key.x)
            )
            .into_bytes(),
        );
    }
    Ok(keys)
}

/// A fresh 256-bit request nonce for one owner measurement call.
fn fresh_nonce() -> Result<String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).map_err(|_| Error::unknown("entropy unavailable"))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

// ────────────────── canonical SupervisorChallenge schema ──────────────────
// Platform `supervisor-continuity.ts`: the signed body is `{challenge:
// SupervisorChallenge, nbf, exp}` under the domain tag — the wrapper adds ONLY
// the bounded expiry; the challenge object is the canonical binding,
// byte-for-byte the platform's shape.

#[path = "supervisor_grant/listener.rs"]
mod listener;
#[path = "supervisor_grant/parse.rs"]
mod parse;

#[cfg(target_os = "linux")]
pub use listener::GrantListener;
pub use listener::{BrokerFenceListener, BrokerFenceTarget};
pub(crate) use parse::{
    canonical_challenge_bytes, canonical_challenge_value, encode_grant_envelope,
    grant_signing_material, parse_challenge_bytes, GrantClaims,
};
use parse::{parse_envelope, parse_supervisor_challenge, sget, uget, verify_signature_with};
pub use parse::{
    parse_request, ExecutorIdentity, LaunchBinding, LaunchRequest, Lineage, Pins, Recipient,
    SupervisorChallenge,
};

/// The one-time-consume outcome. `Consumed` is the only terminal success;
/// `Unknown` covers both a replay and a lost commit ack — never a retry-as-success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConsumeOutcome {
    Consumed,
    Unknown,
}

/// An in-memory replay set — *test-only mechanics*, NOT durable authority.
/// The real durable CAS lives behind the external obligation port
/// ([`ExternalConsume`]); a restored/local DB never auto-loads authority.
#[derive(Default)]
pub(crate) struct TombstoneSet {
    seen: std::collections::HashSet<String>,
}

impl TombstoneSet {
    /// CAS: claim `op` iff absent. First claim → `Consumed`; any re-claim →
    /// `Unknown`. A caller must treat `Unknown` as refusal, never retry.
    pub(crate) fn consume_once(&mut self, op: &str) -> ConsumeOutcome {
        if self.seen.insert(op.to_string()) {
            ConsumeOutcome::Consumed
        } else {
            ConsumeOutcome::Unknown
        }
    }
}

/// The external durable-obligation + one-time-consume port — the authentic
/// owner of the global/company enrollment and the replay CAS. Implemented by
/// an external owner (not this batch); the default is `Err`/unavailable. A
/// lost ack stays `Unknown`, never retried.
///
/// The durable obligation binds the **exact canonical `SupervisorChallenge`**
/// and must exist **before** the installer delivers a grant: `install` only
/// *queries* an already-enrolled challenge via `enrolled`, never enrolls at
/// receipt. `enroll_pending` is the external owner's pre-delivery record;
/// `consume` CASes that exact challenge to consumed; `recheck` re-validates
/// it (including the recipient nonce) before spawn.
pub(crate) trait ExternalConsume {
    /// Durably enroll the obligation for this exact challenge. Called by the
    /// external owner *before* a grant is delivered — never from `install`.
    /// `true` only on a confirmed durable commit.
    fn enroll_pending(&self, challenge: &SupervisorChallenge) -> bool;
    /// Query whether this exact challenge is already durably enrolled — the
    /// pre-delivery gate. `install` refuses a challenge that is not enrolled.
    fn enrolled(&self, challenge: &SupervisorChallenge) -> bool;
    /// One-time CAS of this exact challenge to consumed. Returns `Consumed`
    /// only on a confirmed first-time commit; replay / lost ack / absent
    /// enrollment returns `Unknown`.
    fn consume(&self, challenge: &SupervisorChallenge) -> ConsumeOutcome;
    /// Re-check that this exact challenge's obligation (including the
    /// recipient nonce) still matches before an eventual spawn.
    fn recheck(&self, challenge: &SupervisorChallenge) -> bool;
    /// The current owner epoch for this exact challenge — the external owner's
    /// authoritative value, never caller-supplied. Fallible: a transport or
    /// authority failure is a refusal, never an epoch value.
    fn current_epoch(&self, challenge: &SupervisorChallenge) -> Result<u64>;
}

/// The production external-consume prerequisites: a root-owned protected
/// profile with a pinned grant issuer keyring. The authenticated owner client
/// itself is constructed by [`GrantCore::production_local`]; this factory only
/// refuses a deployment whose reviewed pins are absent. Missing profile or
/// keyring still refuses.
pub(crate) fn production_consume_factory() -> Result<()> {
    let profile = LocalProfile::load_production()?;
    if profile_keyring(&profile)?.is_empty() {
        return Err(Error::rejected(
            "root profile pins no grant issuer keyring — no envelope can verify",
        ));
    }
    Ok(())
}

/// Correlation preflight using the EXISTING grant parser, not a second codec.
/// This is syntax/binding evidence only. Signature, kernel admission and durable
/// consume remain mandatory in `GrantCore::install`; this never consumes.
#[cfg(target_os = "linux")]
pub(super) fn check_transport_binding(
    envelope: &str,
    now: u64,
    operation: &str,
    recipient_generation: &str,
) -> Result<()> {
    let parsed = parse_envelope(envelope, now)?;
    if parsed.claims.challenge.launch.request.challenge != operation
        || parsed.claims.challenge.recipient.generation != recipient_generation
    {
        return Err(Error::rejected("grant transport correlation mismatch"));
    }
    Ok(())
}

/// Private signed-format evidence for the separate CAD-1113 enrolled route.
/// No peer, consume, launch or enrollment authority; fields cannot be literal.
pub(super) struct VerifiedEnvelope {
    claims: GrantClaims,
}
impl VerifiedEnvelope {
    pub(super) fn claims(&self) -> &GrantClaims {
        &self.claims
    }
}
pub(super) fn production_grant_keyring() -> Result<&'static [&'static [u8]]> {
    let _ = SUPERVISOR_KEYRING;
    Err(Error::unknown("grant keyring unavailable"))
}
/// Reuses BOTH existing parsers. The receipt binding bytes are already verified
/// canonical; parsing its challenge preserves optional imageLane presence.
/// Low-level dependency-explicit crypto mechanics, not an admission facade.
pub(super) fn verify_enrolled_format(
    envelope: &str,
    keys: &[&[u8]],
    now: u64,
    canonical_binding: &[u8],
) -> Result<VerifiedEnvelope> {
    let parsed = parse_envelope(envelope, now)?;
    verify_signature_with(&parsed, keys)?;
    let value: serde_json::Value = serde_json::from_slice(canonical_binding)
        .map_err(|_| Error::unknown("canonical enrollment binding unavailable"))?;
    let expected = parse_supervisor_challenge(
        value
            .get("challenge")
            .ok_or_else(|| Error::unknown("canonical challenge unavailable"))?,
    )?;
    if parsed.claims.challenge != expected {
        return Err(Error::unknown("full challenge mismatch"));
    }
    Ok(VerifiedEnvelope {
        claims: parsed.claims,
    })
}

// ─────────────────────────── the fixed action verbs ───────────────────────

/// The verified grant — evidence a correctly-signed, kernel-admitted,
/// in-window envelope over the canonical `SupervisorChallenge` was consumed
/// exactly once against the supervisor's current epoch. **Not** launch
/// authority: the durable external consume and the protected spawn are still
/// `Err`/unavailable this batch.
#[derive(Debug)]
pub struct VerifiedGrant {
    claims: GrantClaims,
    peer: PeerIdentity,
}

impl VerifiedGrant {
    /// The consumed operation id — `launch.request.challenge`, the UUID that
    /// keys the replay tombstone (evidence for the pre-spawn recheck).
    pub(crate) fn op(&self) -> &str {
        &self.challenge().launch.request.challenge
    }
    /// The exact canonical challenge the grant bound.
    pub fn challenge(&self) -> &SupervisorChallenge {
        &self.claims.challenge
    }
}

/// The supervisor's live identity the `challenge` verb echoes — the values a
/// signed grant's `recipient` must bind. Private fields; produced only inside
/// the module from the enrolled supervisor, never a caller literal. There is
/// no supervisor-minted nonce: the canonical `recipient.nonce` is the
/// externally-enrolled pending nonce, not something this endpoint invents.
#[derive(Clone, Debug)]
pub(crate) struct SupervisorRecipient {
    pid: u32,
    starttime: u64,
    generation: String,
    nonce: String,
}

/// The grant-consume core bound to the supervisor's own enrollment — the
/// object that owns the `challenge`/`install` verbs. Separate from the
/// transport ([`GrantListener`]); constructed only from a real
/// `SupervisorEnrollment`, never a caller literal. `GrantCore` has **no**
/// caller-injectable trust — every trust input is a private constant resolved
/// inside `install`/`challenge`.
pub struct GrantCore {
    enrolled: SupervisorEnrollment,
    tomb: TombstoneSet,
    profile: LocalProfile,
    owner: RootOwnerClient,
    keyring: Vec<Vec<u8>>,
    /// The exact allocating launch intents this supervisor prepared, keyed by
    /// the owner-generated operation id (the canonical challenge id).
    prepared: std::collections::HashMap<String, PreparedGrant>,
    /// Verified-install markers: operation id -> owned grant, published only
    /// after `install` fully verifies and the ACK write/flush succeeds. Never
    /// serialized, never reconstructed from a row/ACK/replay; bounded by the
    /// prepared intents and `profile.max_runtimes()`.
    installed: std::collections::HashMap<String, VerifiedGrant>,
}

#[derive(Clone)]
struct PreparedGrant {
    runtime_id: String,
    launch_request: LaunchRequest,
    launch_request_digest: String,
    recipient: Recipient,
    installer_pid: u32,
    installer_starttime: u64,
    owner_epoch: u64,
}

impl GrantCore {
    /// Bind the consume core to the supervisor's live enrollment, the
    /// root-owned profile and an authenticated `RootOwnerClient` (hello_v1 +
    /// kernel peer + pinned owner key). Missing profile/owner/keyring refuses;
    /// there is no caller-injectable trust.
    pub fn production_local(profile: &LocalProfile) -> Result<Self> {
        let enrolled = SupervisorEnrollment::from_facts(
            crate::protected_runtime::local_supervisor_facts(profile)?,
        );
        let owner = RootOwnerClient::connect(profile, enrolled.generation.clone())?;
        let keyring = profile_keyring(profile)?;
        if keyring.is_empty() {
            return Err(Error::rejected(
                "root profile pins no grant issuer keyring — grant delivery refuses",
            ));
        }
        Ok(Self {
            enrolled,
            tomb: TombstoneSet::default(),
            profile: profile.clone(),
            owner,
            keyring,
            prepared: std::collections::HashMap::new(),
            installed: std::collections::HashMap::new(),
        })
    }

    /// Record the exact allocating intent returned by `prepare_runtime`. The
    /// owner-launched installer pid/starttime/generation and the measured
    /// supervisor recipient are bound here; the canonical challenge is still
    /// absent (the owner binds it only at `challenge` → `enroll_pending`).
    pub fn register_prepared(&mut self, prepared: &PreparedRuntime) -> Result<()> {
        if prepared.profile_digest != self.profile.digest() {
            return Err(Error::rejected(
                "prepare reply is for a different protected profile",
            ));
        }
        if prepared.challenge.is_some() || prepared.challenge_digest.is_some() {
            return Err(Error::rejected(
                "prepare reply must not carry a canonical challenge",
            ));
        }
        if prepared.recipient_pid != self.enrolled.pid
            || prepared.recipient_starttime != self.enrolled.starttime
            || prepared.recipient_generation != self.enrolled.generation
        {
            return Err(Error::rejected(
                "prepared recipient is not this live supervisor instance",
            ));
        }
        if prepared.installer_generation != self.profile.installer().generation
            || prepared.installer_pid == 0
            || prepared.installer_starttime == 0
        {
            return Err(Error::rejected(
                "prepared installer is not the owner-enrolled pinned installer",
            ));
        }
        if prepared.owner_epoch != self.owner.owner_epoch() {
            return Err(Error::conflict_coded(
                "owner_epoch_changed",
                "prepared allocation belongs to a previous owner epoch",
            ));
        }
        let canonical = crate::protected_runtime::registry::canonical(&prepared.launch_request)?;
        if crate::protected_runtime::proof::launch_request_digest(&canonical)
            != prepared.launch_request_digest
        {
            return Err(Error::rejected(
                "prepared launch request does not match its committed digest",
            ));
        }
        let launch_request = parse_request(&prepared.launch_request)?;
        if launch_request.challenge != prepared.operation_id
            || launch_request.image != self.profile.image().reference
            || launch_request.identity.company != self.profile.workspace_id()
            || launch_request.identity.instance != prepared.runtime_id
            || launch_request.identity.generation != prepared.generation
            || launch_request.purpose != "fresh_start"
        {
            return Err(Error::rejected(
                "prepared launch request is not the owner intent for this runtime",
            ));
        }
        if self.prepared.contains_key(&prepared.operation_id) {
            return Err(Error::conflict_coded(
                "owner_intent_duplicate",
                "a launch intent is already registered for this operation",
            ));
        }
        self.prepared.insert(
            prepared.operation_id.clone(),
            PreparedGrant {
                runtime_id: prepared.runtime_id.clone(),
                launch_request,
                launch_request_digest: prepared.launch_request_digest.clone(),
                recipient: Recipient {
                    pid: prepared.recipient_pid,
                    starttime: prepared.recipient_starttime.to_string(),
                    generation: prepared.recipient_generation.clone(),
                    nonce: prepared.recipient_nonce.clone(),
                },
                installer_pid: prepared.installer_pid,
                installer_starttime: prepared.installer_starttime,
                owner_epoch: prepared.owner_epoch,
            },
        );
        Ok(())
    }

    /// Publish a verified-install marker. Only `serve_connection` calls this,
    /// after `install` returned Ok and the ACK write+flush succeeded. The
    /// operation must be a registered prepared intent; keep the first marker;
    /// never exceed the profile's runtime bound.
    fn record_installed(&mut self, operation: &str, grant: VerifiedGrant) {
        if !self.prepared.contains_key(operation)
            || self.installed.contains_key(operation)
            || self.installed.len() >= self.profile.max_runtimes() as usize
        {
            return;
        }
        self.installed.insert(operation.to_string(), grant);
    }

    /// Consume and remove the marker for exactly this operation.
    pub fn take_installed(&mut self, operation: &str) -> Option<VerifiedGrant> {
        self.installed.remove(operation)
    }

    /// Remove only this operation's marker (idempotent). Used for one
    /// runtime's failure/timeout/stop/fence; never touches another operation.
    pub fn remove_installed(&mut self, operation: &str) {
        let _ = self.installed.remove(operation);
        let _ = self.prepared.remove(operation);
    }

    /// The authenticated owner fence names a runtime, not a caller-selected
    /// operation. Remove only that exact generation's marker and intent.
    pub fn remove_runtime_installed(&mut self, runtime_id: &str, generation: u64) {
        self.installed.retain(|_, grant| {
            let identity = &grant.challenge().launch.request.identity;
            identity.instance != runtime_id || identity.generation != generation
        });
        self.prepared.retain(|_, intent| {
            intent.runtime_id != runtime_id
                || intent.launch_request.identity.generation != generation
        });
    }

    /// Drop ALL markers. Reserved for global owner-epoch change/invalidate-all
    /// or supervisor shutdown; never for one runtime's failure.
    pub fn clear_installed(&mut self) {
        self.installed.clear();
        self.prepared.clear();
    }

    fn pins(&self) -> Pins {
        Pins {
            source: self.profile.image().source.clone(),
            image: self.profile.image().reference.clone(),
            helper: self.profile.image().helper.clone(),
            node: self.profile.image().node.clone(),
            pi_graph: self.profile.image().pi_graph.clone(),
            policy: self.profile.image().policy.clone(),
        }
    }

    fn lineage(&self) -> Lineage {
        Lineage {
            reference: self.profile.lineage_reference().to_string(),
            database_epoch: self.profile.database_epoch(),
        }
    }

    /// `challenge` — measure the actual kernel installer through the root
    /// owner (`measure_challenge_installer_v1`), verify the signed
    /// challenge-only proof, build the exact canonical challenge from the
    /// registered intent, bind it at the owner (`enroll_pending`) and return
    /// the supervisor recipient. The `ChallengePeerIdentity` this produces is
    /// used nowhere else: it conveys no install/consume/start authority.
    #[cfg(target_os = "linux")]
    fn challenge(
        &self,
        stream: &std::os::unix::net::UnixStream,
        correlation: &super::installer_client::Correlation,
    ) -> Result<SupervisorRecipient> {
        if correlation.installer_generation != self.profile.installer().generation
            || correlation.recipient_generation != self.enrolled.generation
        {
            return Err(Error::rejected(
                "grant correlation is not this pinned installer/supervisor",
            ));
        }
        let prepared = self.prepared.get(&correlation.operation).ok_or_else(|| {
            Error::rejected(
                "no allocating launch intent for this operation — prepare_runtime first",
            )
        })?;
        let (uid_a, pid) = peer_credentials(stream)?;
        if uid_a != 0 {
            return Err(Error::rejected("installer peer is not root"));
        }
        let starttime = crate::peer::proc_starttime(pid)
            .ok_or_else(|| Error::rejected("installer starttime unreadable"))?;
        if prepared.installer_pid != pid || prepared.installer_starttime != starttime {
            return Err(Error::rejected(
                "installer peer is not the owner-enrolled installer for this intent",
            ));
        }
        let nonce = fresh_nonce()?;
        let document = self.owner.measure_challenge_installer(
            &prepared.runtime_id,
            &prepared.launch_request_digest,
            pid,
            starttime,
            &nonce,
        )?;
        let peer_identity = verify_challenge_peer_proof(
            &self.profile,
            &document,
            &nonce,
            self.enrolled.pid,
            self.enrolled.starttime,
            &self.enrolled.generation,
            &prepared.runtime_id,
            &prepared.launch_request_digest,
            pid,
            starttime,
            prepared.owner_epoch,
        )?;
        // Re-read the kernel peer AFTER the owner measurement: the pid must
        // still name the same live installer, never a reused one.
        let (uid_b, pid_b) = peer_credentials(stream)?;
        let starttime_b = crate::peer::proc_starttime(pid_b)
            .ok_or_else(|| Error::rejected("installer exited during measurement"))?;
        if uid_b != 0
            || pid_b != peer_identity.installer_pid
            || starttime_b != peer_identity.installer_starttime
        {
            return Err(Error::rejected(
                "installer kernel peer changed under measurement",
            ));
        }
        let challenge = SupervisorChallenge {
            launch: LaunchBinding {
                epoch: prepared.owner_epoch,
                request: prepared.launch_request.clone(),
            },
            recipient: prepared.recipient.clone(),
            pins: self.pins(),
            lineage: self.lineage(),
        };
        self.owner
            .enroll_pending(&prepared.runtime_id, &challenge)?;
        Ok(SupervisorRecipient {
            pid: self.enrolled.pid,
            starttime: self.enrolled.starttime,
            generation: self.enrolled.generation.clone(),
            nonce: prepared.recipient.nonce.clone(),
        })
    }

    /// `install` — measure the actual kernel installer through the root owner
    /// (`measure_installer_v1`), verify the signed prepared proof, verify the
    /// signed grant against the root-pinned issuer keyring, then require the
    /// exact prepared/allocated challenge and the supervisor's current epoch
    /// before one-time consume + recheck. A `ChallengePeerIdentity` cannot be
    /// passed here: install requires the distinct [`PeerIdentity`].
    #[cfg(target_os = "linux")]
    fn install(
        &mut self,
        stream: &std::os::unix::net::UnixStream,
        envelope: &str,
        correlation: &super::installer_client::Correlation,
        now: u64,
    ) -> Result<VerifiedGrant> {
        let parsed = parse_envelope(envelope, now)?;
        {
            let keyring: Vec<&[u8]> = self.keyring.iter().map(|k| k.as_slice()).collect();
            verify_signature_with(&parsed, &keyring)?;
        }
        let claims = parsed.claims;
        let sc = &claims.challenge;
        if sc.launch.request.challenge != correlation.operation
            || sc.recipient.generation != correlation.recipient_generation
            || correlation.recipient_generation != self.enrolled.generation
            || correlation.installer_generation != self.profile.installer().generation
        {
            return Err(Error::rejected("grant transport correlation mismatch"));
        }
        let prepared = self
            .prepared
            .get(&sc.launch.request.challenge)
            .cloned()
            .ok_or_else(|| Error::rejected("grant does not name a prepared launch intent"))?;
        if sc.launch.request != prepared.launch_request
            || sc.recipient != prepared.recipient
            || sc.launch.epoch != prepared.owner_epoch
            || sc.pins != self.pins()
            || sc.lineage != self.lineage()
        {
            return Err(Error::rejected(
                "grant does not bind the exact prepared launch intent",
            ));
        }
        let (uid, pid) = peer_credentials(stream)?;
        if uid != 0 {
            return Err(Error::rejected("install peer is not root"));
        }
        let starttime = crate::peer::proc_starttime(pid)
            .ok_or_else(|| Error::rejected("installer starttime unreadable"))?;
        if prepared.installer_pid != pid || prepared.installer_starttime != starttime {
            return Err(Error::rejected(
                "installer peer is not the owner-enrolled installer for this intent",
            ));
        }
        let nonce = fresh_nonce()?;
        let canonical = canonical_challenge_bytes(sc)?;
        let digest = crate::protected_runtime::store::challenge_digest(&canonical);
        let document = self
            .owner
            .measure_installer(&digest, pid, starttime, &nonce)?;
        let peer = verify_installer_proof(
            &self.profile,
            &document,
            &nonce,
            self.enrolled.pid,
            self.enrolled.starttime,
            &digest,
            pid,
            starttime,
            prepared.owner_epoch,
        )?;
        let (uid_b, pid_b) = peer_credentials(stream)?;
        let starttime_b = crate::peer::proc_starttime(pid_b)
            .ok_or_else(|| Error::rejected("installer exited during measurement"))?;
        if uid_b != 0 || pid_b != peer.installer_pid || starttime_b != peer.installer_starttime {
            return Err(Error::rejected(
                "installer kernel peer changed under measurement",
            ));
        }
        // The durable obligation must ALREADY be prepared — install never
        // enrolls at receipt.
        if !ExternalConsume::enrolled(&self.owner, sc) {
            return Err(Error::rejected(
                "no durable prepared obligation for this challenge",
            ));
        }
        // The grant's recipient must name THIS live supervisor instance.
        if sc.recipient.pid != self.enrolled.pid
            || sc.recipient.generation != self.enrolled.generation
        {
            return Err(Error::rejected(
                "grant recipient does not name this supervisor instance",
            ));
        }
        let recip_start: u64 = sc
            .recipient
            .starttime
            .parse()
            .map_err(|_| Error::rejected("recipient.starttime not numeric"))?;
        if recip_start != self.enrolled.starttime {
            return Err(Error::rejected(
                "recipient.starttime != enrolled supervisor",
            ));
        }
        if !ExternalConsume::recheck(&self.owner, sc) {
            return Err(Error::rejected(
                "grant recipient.nonce/obligation does not match the prepared pending",
            ));
        }
        let epoch = ExternalConsume::current_epoch(&self.owner, sc)?;
        if sc.launch.epoch != epoch {
            return Err(Error::rejected(format!(
                "grant epoch {} != the supervisor's current epoch {}",
                sc.launch.epoch, epoch
            )));
        }
        let op = &sc.launch.request.challenge;
        if self.tomb.consume_once(op) != ConsumeOutcome::Consumed {
            return Err(Error::rejected(format!("grant op '{op}' already consumed")));
        }
        match ExternalConsume::consume(&self.owner, sc) {
            ConsumeOutcome::Consumed => {}
            ConsumeOutcome::Unknown => {
                return Err(Error::rejected(format!(
                    "external consume for op '{op}' returned UNKNOWN — never \
                     retried as success"
                )))
            }
        }
        if !ExternalConsume::recheck(&self.owner, sc) {
            return Err(Error::rejected(
                "external obligation recheck failed before spawn",
            ));
        }
        Ok(VerifiedGrant { claims, peer })
    }
}

// ─────────────────────── the private Unix transport ───────────────────────

fn wall_clock_seconds() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| Error::unknown("wall clock unavailable"))
}

#[cfg(test)]
#[path = "supervisor_grant/tests.rs"]
mod tests;
