//! Shared daemon initialization helpers, notifications, and PM access.

use super::*;

impl Default for Notify {
    fn default() -> Self {
        Self::new()
    }
}

impl Notify {
    pub fn new() -> Self {
        Self {
            lock: Mutex::new(0),
            cv: Condvar::new(),
        }
    }
    pub fn notify_all(&self) {
        let mut gen = self.lock.lock().unwrap();
        *gen = gen.wrapping_add(1);
        self.cv.notify_all();
    }
    /// Generation to sample before checking a condition that
    /// `notify_all` is meant to republish.
    pub fn ticket(&self) -> u64 {
        *self.lock.lock().unwrap()
    }
    /// Wait until `deadline`; returns false if it expired.
    /// A notify that arrives before this call is not remembered —
    /// sample [`ticket`](Self::ticket) first when that gap matters.
    pub fn wait_until(&self, deadline: Instant) -> bool {
        let guard = self.lock.lock().unwrap();
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        let _ = self.cv.wait_timeout(guard, remaining).unwrap();
        Instant::now() < deadline
    }
    /// Wait until `deadline` or until `notify_all` has run since
    /// `ticket`. Returns false if the deadline expired with the
    /// generation unchanged.
    pub fn wait_if_unchanged(&self, ticket: u64, deadline: Instant) -> bool {
        let mut gen = self.lock.lock().unwrap();
        loop {
            if *gen != ticket {
                return true;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = self.cv.wait_timeout(gen, remaining).unwrap();
            gen = guard;
            if result.timed_out() && *gen == ticket {
                return false;
            }
        }
    }
}

impl Shared {
    /// Exercise the production delivery guard from the signed-board fixture.
    #[cfg(feature = "test-seam")]
    #[doc(hidden)]
    pub fn delivery_start_for_acceptance(
        &self,
        issue: &str,
        project: &str,
        worker: &str,
        receipt: &str,
    ) -> Result<()> {
        self.delivery_start(issue, project, worker, receipt)
    }

    pub(super) fn wake(&self) {
        self.changed.notify_all();
    }

    /// CAD-1700: one push revision for the master's `master` frame. The
    /// assistant and permission writes it covers live in per-install stores
    /// the stamp cannot read cheaply, so each write bumps this and wakes the
    /// watchers.
    pub(super) fn bump_master_rev(&self) {
        self.master_rev
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.wake();
    }

    /// The tracker dir recipes and memory are read from: this daemon's own
    /// `CADENCE_PM_DIR` (its per-instance env — tests), else the
    /// process default.
    pub(super) fn pm_dir(&self) -> Result<PathBuf> {
        pm_dir_of(&self.provider_env)
    }

    /// The one way daemon code opens the tracker — `Pm::at` over this
    /// daemon's pm_dir plus the lease when `hosted.lease` is on, so a
    /// fenced daemon's tracker writes refuse and a leased daemon's
    /// commits carry `Lease-Epoch`. Every RPC `Pm::at(&self.pm_dir())`
    /// goes through here.
    /// Pi launch policy from the settings row. `None` is an absent policy
    /// and denies every Pi model. There is no `pm.yaml` fallback.
    pub(crate) fn stored_pi_policy(&self) -> Result<Option<crate::pi_policy::PiPolicy>> {
        self.store.pi_policy()
    }

    pub(super) fn pm(&self) -> Result<crate::issue::Pm> {
        self.pm_at(&self.pm_dir()?)
    }

    /// [`Self::pm`] at an explicit dir — for seams whose signature
    /// already carries the tracker path (checkup's dispatch seam,
    /// `route_answer`'s test calls).
    pub(super) fn pm_at(&self, pm_dir: &Path) -> Result<crate::issue::Pm> {
        let mut pm = crate::issue::Pm::at(pm_dir)?;
        if let Some(lease) = &self.lease {
            pm.attach_lease(lease.pm_lease());
        }
        Ok(pm)
    }
}
