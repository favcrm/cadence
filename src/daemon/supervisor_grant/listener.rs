use super::*;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};

/// The private grant listener — a *new* Unix socket owned by `SUPERVISOR_UID`,
/// separate from `cadence.sock`, serving the two fixed verbs. Bounded framing:
/// one newline-terminated request line, ≤ [`MAX_ENVELOPE_BYTES`].
///
/// The production listener is bound by the pinned supervisor uid inside a
/// root-owned `root:supervisor_gid 0770` directory; the root installer connects
/// (root bypasses DAC), and every accepted peer is measured by the root owner
/// through the signed challenge/installer proofs. The listener path is not
/// itself authority.
#[cfg(target_os = "linux")]
pub struct GrantListener {
    listener: std::os::unix::net::UnixListener,
}

#[cfg(target_os = "linux")]
impl GrantListener {
    /// Bind the production grant listener as the pinned supervisor account.
    pub fn listen_production() -> Result<Self> {
        let profile = LocalProfile::load_production()?;
        let euid = unsafe { libc::geteuid() };
        if euid != profile.supervisor().uid {
            return Err(Error::rejected(
                "grant listener requires the pinned supervisor uid",
            ));
        }
        let path = std::path::Path::new(PRODUCTION_GRANT_SOCK);
        let parent = path
            .parent()
            .ok_or_else(|| Error::rejected("grant socket path has no parent"))?;
        let meta = std::fs::symlink_metadata(parent)
            .map_err(|_| Error::rejected("grant socket parent is missing"))?;
        if !meta.is_dir() || meta.uid() != 0 || meta.gid() != profile.supervisor().gid {
            return Err(Error::rejected(
                "grant socket parent must be a root-owned directory in the supervisor group",
            ));
        }
        let mode = meta.mode() & 0o777;
        if mode & 0o007 != 0 || mode & 0o070 == 0 || mode & 0o200 == 0 {
            return Err(Error::rejected(
                "grant socket parent must be 0770 root:supervisor_gid",
            ));
        }
        if let Ok(stale) = std::fs::symlink_metadata(path) {
            if !stale.file_type().is_socket() || stale.uid() != euid || stale.mode() & 0o077 != 0 {
                return Err(Error::rejected(
                    "grant socket path is not a stale supervisor-owned private socket",
                ));
            }
            std::fs::remove_file(path)
                .map_err(|_| Error::rejected("stale grant socket cannot be replaced"))?;
        }
        let listener = std::os::unix::net::UnixListener::bind(path)
            .map_err(|_| Error::rejected("grant socket cannot be bound"))?;
        let mut perms = std::fs::metadata(path)
            .map_err(|_| Error::rejected("grant socket metadata is unreadable"))?
            .permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)
            .map_err(|_| Error::rejected("grant socket mode cannot be set"))?;
        Ok(Self { listener })
    }

    /// Separate typed enrolled route. No legacy UID0 admission is widened.
    /// All production receiver factories refuse, before any request is read.
    #[cfg(target_arch = "x86_64")]
    pub(super) fn serve_enrolled_once(&self) -> Result<()> {
        // Missing authority refuses before accept/read, not after consume.
        let until = std::time::Instant::now() + REQUEST_BUDGET;
        let receiver = crate::daemon::installer_enrolled::production_enrolled_receiver()?;
        // This separately typed loop owns the listener (no legacy dispatch).
        self.listener
            .set_nonblocking(true)
            .map_err(|_| Error::unknown("enrolled listener UNKNOWN"))?;
        crate::daemon::installer_client::Deadline::until(until)
            .wait(self.listener.as_raw_fd(), libc::POLLIN)?;
        let (stream, _) = self
            .listener
            .accept()
            .map_err(|_| Error::unknown("enrolled accept UNKNOWN"))?;
        receiver.serve_until(&stream, until)
    }

    /// `#[cfg(test)]`-only bind at an arbitrary path — used by ordinary-uid
    /// socket tests to exercise the framing/admission mechanics without a
    /// provisioned supervisor dir. NOT a production authority path.
    #[cfg(test)]
    fn bind_at(path: &std::path::Path) -> Result<Self> {
        let listener = std::os::unix::net::UnixListener::bind(path)
            .map_err(|e| Error::rejected(format!("grant listener bind failed: {e}")))?;
        Ok(Self { listener })
    }

    /// Read one newline-terminated request into `buf`, incrementally, under a
    /// single **absolute** `Instant` deadline for the whole request plus a
    /// hard byte cap (≤ `MAX_ENVELOPE_BYTES` + 1). The socket read timeout is
    /// recomputed to the *remaining* budget before each `read`, so a slow
    /// trickle (a byte every few seconds) cannot hold the server — the total
    /// elapsed time is bounded, not per-read. Rejects an oversize line, a
    /// missing newline, a closed stream, or an elapsed deadline; never
    /// allocates unboundedly before the bound is checked.
    ///
    /// `budget` is the whole-request deadline; `#[cfg(test)]` injects a short
    /// one for the slow-trickle regression. Production callers pass the fixed
    /// `REQUEST_BUDGET`.
    #[cfg(target_os = "linux")]
    pub(super) fn read_request(
        stream: &std::os::unix::net::UnixStream,
        budget: std::time::Duration,
    ) -> Result<String> {
        use std::io::Read;
        let deadline = std::time::Instant::now() + budget;
        let mut buf: Vec<u8> = Vec::with_capacity(1024);
        let mut chunk = [0u8; 4096];
        let mut s = stream;
        loop {
            // Recompute the remaining budget and refuse the whole request once
            // it elapses — the deadline is absolute, not per-read.
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(Error::rejected("grant request deadline elapsed"));
            }
            let remaining_budget = deadline - now;
            s.set_read_timeout(Some(remaining_budget))
                .map_err(|e| Error::rejected(format!("grant read deadline failed: {e}")))?;
            // Bound the read window: never read past MAX_ENVELOPE_BYTES + 1, so
            // a peer streaming more than the cap is refused before the buffer
            // grows unboundedly — and the cap is checked *before* each read.
            let remaining_bytes = MAX_ENVELOPE_BYTES + 1 - buf.len();
            if remaining_bytes == 0 {
                return Err(Error::rejected("grant request exceeds the size bound"));
            }
            let want = std::cmp::min(remaining_bytes, chunk.len());
            match s.read(&mut chunk[..want]) {
                Ok(0) => {
                    return Err(Error::rejected(
                        "grant request closed without a newline terminator",
                    ))
                }
                Ok(n) => {
                    let got = &chunk[..n];
                    if let Some(pos) = got.iter().position(|&b| b == b'\n') {
                        if pos + 1 != got.len() {
                            return Err(Error::rejected("trailing grant request bytes"));
                        }
                        buf.extend_from_slice(&got[..pos]);
                        break;
                    }
                    buf.extend_from_slice(got);
                }
                // A WouldBlock/TimedOut is the deadline firing — refuse.
                Err(e) => return Err(Error::rejected(format!("grant request read failed: {e}"))),
            }
        }
        if buf.len() > MAX_ENVELOPE_BYTES {
            return Err(Error::rejected("grant request exceeds the size bound"));
        }
        String::from_utf8(buf).map_err(|_| Error::rejected("grant request is not UTF-8"))
    }

    /// Accept one production grant connection without holding the core. The
    /// caller locks the grant core only for `serve_accepted`, so `prepare`
    /// can register an allocation while the listener waits.
    #[cfg(target_os = "linux")]
    pub fn accept_production(&self) -> Result<std::os::unix::net::UnixStream> {
        let (stream, _addr) = self
            .listener
            .accept()
            .map_err(|_| Error::unknown("grant accept unavailable"))?;
        Ok(stream)
    }

    /// Serve one already-accepted connection with the caller's locked core.
    #[cfg(target_os = "linux")]
    pub fn serve_accepted(
        &self,
        stream: &std::os::unix::net::UnixStream,
        core: &mut GrantCore,
    ) -> Result<String> {
        let now = wall_clock_seconds()?;
        self.serve_connection(stream, core, now)
    }

    /// Serve the production grant listener, one bounded connection at a time.
    /// A refused connection never becomes a grant.
    pub(crate) fn serve_production(&self, core: &mut GrantCore) -> Result<()> {
        loop {
            let now = wall_clock_seconds()?;
            let (stream, _addr) = self
                .listener
                .accept()
                .map_err(|_| Error::unknown("grant accept unavailable"))?;
            let _ = self.serve_connection(&stream, core, now);
        }
    }

    /// Serve exactly one accepted connection — the qualification/smoke entry.
    pub(crate) fn serve_production_once(&self, core: &mut GrantCore) -> Result<String> {
        let now = wall_clock_seconds()?;
        let (stream, _addr) = self
            .listener
            .accept()
            .map_err(|_| Error::unknown("grant accept unavailable"))?;
        self.serve_connection(&stream, core, now)
    }

    /// Handle one bounded request: only the two fixed correlated verbs. Both
    /// proofs are produced by the authenticated root owner; a failure returns
    /// a framed `err` and never an acknowledged consume.
    #[cfg(target_os = "linux")]
    fn serve_connection(
        &self,
        stream: &std::os::unix::net::UnixStream,
        core: &mut GrantCore,
        now: u64,
    ) -> Result<String> {
        use std::io::Write;
        stream
            .set_write_timeout(Some(RESPONSE_BUDGET))
            .map_err(|e| Error::rejected(format!("grant write deadline failed: {e}")))?;
        let req = Self::read_request(stream, REQUEST_BUDGET)?;
        let request = crate::daemon::installer_client::Request::parse(&req)?;
        // Compute the response as a Result WITHOUT `?` — a refusal must still
        // send the framed `err` line, not silently drop the connection.
        let mut installed: Option<VerifiedGrant> = None;
        let response: Result<String> = (|| {
            if request.correlation.recipient_generation != core.enrolled.generation {
                return Err(Error::rejected("recipient generation correlation mismatch"));
            }
            match request.action {
                crate::daemon::installer_client::Action::Challenge => {
                    core.challenge(stream, &request.correlation)?;
                }
                crate::daemon::installer_client::Action::Install => {
                    let envelope = request
                        .envelope
                        .ok_or_else(|| Error::rejected("missing grant"))?;
                    check_transport_binding(
                        envelope,
                        now,
                        &request.correlation.operation,
                        &request.correlation.recipient_generation,
                    )?;
                    let grant = core.install(stream, envelope, &request.correlation, now)?;
                    installed = Some(grant);
                }
            }
            // Only emitted AFTER the signed owner proofs, signature and durable
            // consume. The two generations are never compared to each other.
            let ack = request.acknowledgement(core.enrolled.pid, core.enrolled.starttime);
            Ok(ack
                .strip_prefix("ok ")
                .expect("fixed ack prefix")
                .strip_suffix('\n')
                .expect("fixed ack terminator")
                .to_string())
        })();
        let acknowledged = response.is_ok();
        let out = match &response {
            Ok(body) => format!("ok {body}\n"),
            Err(e) => format!("err {e}\n"),
        };
        let mut target = stream;
        target
            .write_all(out.as_bytes())
            .map_err(|e| Error::rejected(format!("grant response write failed: {e}")))?;
        target
            .flush()
            .map_err(|e| Error::rejected(format!("grant response flush failed: {e}")))?;
        // Publish only after the full install verification AND the ACK
        // write/flush succeeded. A failed write/consume is never a marker.
        if acknowledged {
            if let Some(grant) = installed {
                core.record_installed(&request.correlation.operation, grant);
            }
        }
        response
    }

    /// `#[cfg(test)]`-only single-connection wrapper for socket mechanics.
    #[cfg(test)]
    fn serve_once(
        &self,
        core: &mut GrantCore,
        _ext: &dyn ExternalConsume,
        now: u64,
    ) -> Result<String> {
        let (stream, _addr) = self
            .listener
            .accept()
            .map_err(|e| Error::rejected(format!("grant accept failed: {e}")))?;
        self.serve_connection(&stream, core, now)
    }
}

// ────────────────── coordinator drive + broker fence listener ─────────────

/// The broker's own generation writer fence. The owner calls this while the
/// supervisor is blocked waiting for the owner's `fence` reply, so the daemon
/// serves it on a dedicated thread. The implementation must refuse an unknown
/// runtime/generation and must not report success without taking the writer
/// fence (short current-eligibility reader).
pub trait BrokerFenceTarget: Send + Sync {
    #[cfg(target_os = "linux")]
    fn verify_owner_callback(
        &self,
        stream: &std::os::unix::net::UnixStream,
        owner_epoch: u64,
    ) -> Result<()>;
    fn fence_generation(
        &self,
        runtime_id: &str,
        owner_epoch: u64,
        generation: u64,
        reason: &str,
    ) -> Result<()>;
}

/// The supervisor-owned broker fence listener. Its dedicated parent is
/// `root:supervisor_gid 0770`, beneath the owner's `0750` run directory.
/// It accepts only the authenticated live root owner PID/starttime/epoch and
/// a request body signed with the profile-pinned owner key.
#[cfg(target_os = "linux")]
pub struct BrokerFenceListener {
    listener: std::os::unix::net::UnixListener,
    profile: LocalProfile,
}

#[cfg(target_os = "linux")]
impl BrokerFenceListener {
    pub fn listen_production(profile: &LocalProfile) -> Result<Self> {
        let euid = unsafe { libc::geteuid() };
        if euid != profile.supervisor().uid {
            return Err(Error::rejected(
                "broker fence listener requires the pinned supervisor uid",
            ));
        }
        let path = profile.broker_fence_socket();
        let parent = path
            .parent()
            .ok_or_else(|| Error::rejected("broker fence path has no parent"))?;
        let meta = std::fs::symlink_metadata(parent)
            .map_err(|_| Error::rejected("broker fence parent is missing"))?;
        if !meta.is_dir() || meta.uid() != 0 || meta.gid() != profile.supervisor().gid {
            return Err(Error::rejected(
                "broker fence parent must be a root-owned directory in the supervisor group",
            ));
        }
        let mode = meta.mode() & 0o777;
        if mode & 0o007 != 0 || mode & 0o070 == 0 || mode & 0o200 == 0 {
            return Err(Error::rejected(
                "broker fence parent must be 0770 root:supervisor_gid",
            ));
        }
        if let Ok(stale) = std::fs::symlink_metadata(&path) {
            if !stale.file_type().is_socket() || stale.uid() != euid || stale.mode() & 0o077 != 0 {
                return Err(Error::rejected(
                    "broker fence path is not a stale supervisor-owned private socket",
                ));
            }
            std::fs::remove_file(&path)
                .map_err(|_| Error::rejected("stale broker fence socket cannot be replaced"))?;
        }
        let listener = std::os::unix::net::UnixListener::bind(&path)
            .map_err(|_| Error::rejected("broker fence socket cannot be bound"))?;
        let mut perms = std::fs::metadata(&path)
            .map_err(|_| Error::rejected("broker fence metadata is unreadable"))?
            .permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(&path, perms)
            .map_err(|_| Error::rejected("broker fence mode cannot be set"))?;
        Ok(Self {
            listener,
            profile: profile.clone(),
        })
    }

    /// Serve the fence listener forever, one bounded connection per thread.
    /// The target takes the real writer fence; its reply is only sent after
    /// that fence is held.
    pub fn serve(self: std::sync::Arc<Self>, target: std::sync::Arc<dyn BrokerFenceTarget>) {
        for incoming in self.listener.incoming() {
            let Ok(stream) = incoming else { continue };
            let me = std::sync::Arc::clone(&self);
            let target = std::sync::Arc::clone(&target);
            std::thread::spawn(move || {
                let _ = me.handle(&stream, target.as_ref());
            });
        }
    }

    fn handle(
        &self,
        mut stream: &std::os::unix::net::UnixStream,
        target: &dyn BrokerFenceTarget,
    ) -> Result<()> {
        use std::io::Write;
        if crate::protected_runtime::peer::credentials(stream)?.0 != 0 {
            return Err(Error::rejected("broker fence caller is not uid 0"));
        }
        let body = GrantListener::read_request(stream, REQUEST_BUDGET)?;
        let value = crate::protected_runtime::strict::parse(body.as_bytes())?;
        let m = crate::protected_runtime::strict::object(
            &value,
            &[
                "v",
                "kind",
                "runtime_id",
                "owner_epoch",
                "expected_generation",
                "reason",
                "nonce",
                "signature",
            ],
        )?;
        let response = (|| -> Result<serde_json::Value> {
            if crate::protected_runtime::strict::safe_u64(m, "v")? != 1
                || crate::protected_runtime::strict::string(m, "kind")? != "broker_fence"
            {
                return Err(Error::rejected("broker fence request is malformed"));
            }
            let runtime_id = crate::protected_runtime::strict::string(m, "runtime_id")?;
            let owner_epoch = crate::protected_runtime::strict::safe_u64(m, "owner_epoch")?;
            let generation = crate::protected_runtime::strict::safe_u64(m, "expected_generation")?;
            let reason = crate::protected_runtime::strict::string(m, "reason")?;
            let nonce = crate::protected_runtime::strict::string(m, "nonce")?;
            let signature = crate::protected_runtime::keys::decode_b64(
                crate::protected_runtime::strict::string(m, "signature")?,
            )?;
            let material = crate::protected_runtime::keys::fence_material(
                runtime_id,
                owner_epoch,
                generation,
                reason,
                nonce,
            )?;
            crate::protected_runtime::keys::verify_fence_signature(
                &self.profile,
                &material,
                &signature,
            )?;
            target.verify_owner_callback(stream, owner_epoch)?;
            target.fence_generation(runtime_id, owner_epoch, generation, reason)?;
            target.verify_owner_callback(stream, owner_epoch)?;
            let fenced_at_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::unknown("fence clock unavailable"))?
                .as_millis() as u64;
            Ok(serde_json::json!({
                "v": 1,
                "runtime_id": runtime_id,
                "owner_epoch": owner_epoch,
                "generation": generation,
                "nonce": nonce,
                "fenced_at_ms": fenced_at_ms
            }))
        })();
        let payload = match response {
            Ok(data) => crate::protected_runtime::frame::ok(data),
            Err(e) => crate::protected_runtime::frame::err(
                if e.kind() == "rejected" {
                    "management_forbidden"
                } else {
                    "unavailable"
                },
                "broker fence refused",
            ),
        };
        crate::protected_runtime::frame::write_frame(stream, &payload, RESPONSE_BUDGET)?;
        let _ = stream.flush();
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
pub struct BrokerFenceListener;

#[cfg(not(target_os = "linux"))]
impl BrokerFenceListener {
    pub fn listen_production(_profile: &LocalProfile) -> Result<Self> {
        Err(Error::rejected("broker fence listener is Linux-only"))
    }
    pub fn serve(self: std::sync::Arc<Self>, _target: std::sync::Arc<dyn BrokerFenceTarget>) {}
}
