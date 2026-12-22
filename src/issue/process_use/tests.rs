use super::*;

/// CAD-1196: PID 2's empty ns link is replaced by the caller's NSpid
/// having exactly one entry; nested, absent, duplicated or zero fail.
#[cfg(target_os = "linux")]
#[test]
fn nspid_proof_needs_exactly_one_entry() {
    assert!(status_has_single_nspid(
        "Name:\tx\nNSpid:\t1234\nSeccomp:\t0\n"
    ));
    assert!(!status_has_single_nspid("NSpid:\t1234\t7\n"));
    assert!(!status_has_single_nspid("NSpid:\t0\n"));
    assert!(!status_has_single_nspid("NSpid:\n"));
    assert!(!status_has_single_nspid("NSpid:\tx\n"));
    assert!(!status_has_single_nspid("Name:\tx\n"));
    assert!(!status_has_single_nspid("NSpid:\t1\nNSpid:\t1\n"));
}

/// Keep the child alive until the first recheck has seen it running. Closing
/// stdin then drives the actual Linux exit notification, without a timing race.
#[cfg(target_os = "linux")]
#[test]
fn exit_after_the_first_live_recheck_requires_fresh_proc_evidence() {
    use std::process::{Command, Stdio};

    let view = ProcView::open(Path::new("/proc")).unwrap();
    let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    let input = child.stdin.take().unwrap();
    let timed_out = confirm_pid_exit(&view, pid, true, || wait_for_exit(pid, 0));
    let still_live = confirm_pid_exit(&view, pid, true, || true);
    let exited = confirm_pid_exit(&view, pid, true, || {
        drop(input);
        wait_for_exit(pid, 5_000)
    });
    child.wait().unwrap();
    assert!(!timed_out.unwrap(), "a timeout cannot excuse a live PID");
    assert!(
        !still_live.unwrap(),
        "a wakeup alone cannot excuse a live PID"
    );
    assert!(exited.unwrap(), "an exit during the recheck must resolve");
}

/// CAD-1196: PermissionDenied is explained only by a cwd entry the
/// kernel gave to another uid/gid (foreign or non-dumpable process) or
/// by extra permitted capabilities; status credentials never excuse.
#[cfg(target_os = "linux")]
#[test]
fn policy_explains_only_what_the_kernel_rule_denies() {
    let caller = Caller {
        euid: 1000,
        egid: 1000,
        cap_prm: Some(0),
    };
    let caps = |cap: &str| format!("CapPrm:\t{cap}\n");
    let none = caps("0000000000000000");
    assert!(!policy_denies_read(&none, caller, Some((1000, 1000))));
    assert!(!policy_denies_read(&none, caller, None));
    // Entry owned by root (non-dumpable) or by another uid or gid.
    assert!(policy_denies_read(&none, caller, Some((0, 0))));
    assert!(policy_denies_read(&none, caller, Some((1001, 1000))));
    assert!(policy_denies_read(&none, caller, Some((1000, 4))));
    // A status claiming a foreign uid does not excuse an own-owned entry.
    let status = "Uid:\t0\t0\t0\t0\nGid:\t0\t0\t0\t0\nCapPrm:\t0\n";
    assert!(!policy_denies_read(status, caller, Some((1000, 1000))));
    // Extra permitted capability; a subset is not an explanation.
    let extra = caps("0000000800000000");
    assert!(policy_denies_read(&extra, caller, Some((1000, 1000))));
    let held = Caller {
        cap_prm: Some(0x8_0000_0000),
        ..caller
    };
    assert!(!policy_denies_read(&extra, held, Some((1000, 1000))));
    // Unknown caller caps or a malformed target line never excuse.
    let blind = Caller {
        cap_prm: None,
        ..caller
    };
    assert!(!policy_denies_read(&extra, blind, Some((1000, 1000))));
    assert!(!policy_denies_read(
        "CapPrm:\tzz\n",
        caller,
        Some((1000, 1000))
    ));
}

/// CAD-1196 reviewer-written acceptance check for the process-enumeration
/// gate: every refusal is driven through `process_use_under_from_proc_root`
/// (the real guard) over a synthetic proc tree that starts from a state
/// where the scan completes cleanly, so each case isolates one guard.
#[cfg(all(test, target_os = "linux"))]
mod cad1196_acceptance {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use tempfile::{Builder, TempDir};

    struct Proc {
        _root: TempDir,
        proc_root: PathBuf,
        lane: PathBuf,
    }

    impl Proc {
        fn new() -> Self {
            let root = Builder::new().prefix("c1196u-").tempdir_in("/tmp").unwrap();
            let proc_root = root.path().join("proc");
            let lane = root.path().join("lane");
            std::fs::create_dir_all(&lane).unwrap();
            std::fs::create_dir_all(proc_root.join("self/ns")).unwrap();
            std::fs::create_dir_all(proc_root.join("2/ns")).unwrap();
            let canon = proc_root.canonicalize().unwrap();
            let p = Self {
                _root: root,
                proc_root,
                lane,
            };
            p.mountinfo(&canon, "rw");
            std::fs::write(p.proc_root.join("self/kernel-release"), "7.0.0\n").unwrap();
            p.kthreadd(2_097_152);
            symlink("pid:[42]", p.proc_root.join("self/ns/pid")).unwrap();
            symlink("pid:[42]", p.proc_root.join("2/ns/pid")).unwrap();
            std::fs::write(
                p.proc_root.join("self/status"),
                "Name:\tt\nState:\tR (running)\nNSpid:\t7\nCapPrm:\t0000000000000000\n",
            )
            .unwrap();
            p.process(2, Path::new("/"), &[]);
            p
        }

        fn mountinfo(&self, canon: &Path, opts: &str) {
            std::fs::write(
                self.proc_root.join("self/mountinfo"),
                format!(
                    "1 23 0:55 / {} rw,nosuid,nodev,noexec,relatime - proc proc {opts}\n",
                    canon.display()
                ),
            )
            .unwrap();
        }

        fn kthreadd(&self, flags: u64) {
            std::fs::write(
                self.proc_root.join("2/stat"),
                format!("2 (kthreadd) S 0 0 0 0 -1 {flags} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n"),
            )
            .unwrap();
        }

        fn relink(&self, rel: &str, target: &str) {
            let path = self.proc_root.join(rel);
            let _ = std::fs::remove_file(&path);
            symlink(target, path).unwrap();
        }

        /// An own-uid, fully readable process.
        fn process(&self, pid: u32, cwd: &Path, fds: &[&Path]) -> PathBuf {
            let dir = self.proc_root.join(pid.to_string());
            std::fs::create_dir_all(dir.join("fd")).unwrap();
            let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
            std::fs::write(
                dir.join("status"),
                format!(
                    "Name:\tfixture\nState:\tS (sleeping)\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\nGroups:\t{gid}\nCapEff:\t0000000000000000\nCapPrm:\t0000000000000000\n"
                ),
            )
            .unwrap();
            symlink(cwd, dir.join("cwd")).unwrap();
            for (i, fd) in fds.iter().enumerate() {
                symlink(fd, dir.join("fd").join((3 + i).to_string())).unwrap();
            }
            dir
        }

        fn scan(&self) -> ProcessUse {
            process_use_under_from_proc_root(&self.lane, &self.proc_root).unwrap()
        }

        fn refused(&self, expect: &str) {
            let uses = self.scan();
            let err = uses.enumeration_error.expect("scan must be incomplete");
            assert!(err.contains(expect), "expected {expect:?} in {err:?}");
        }
    }

    #[test]
    fn complete_synthetic_view_with_harmless_process_is_clean() {
        let p = Proc::new();
        p.process(900, Path::new("/"), &[]);
        let uses = p.scan();
        assert!(
            uses.enumeration_error.is_none(),
            "{:?}",
            uses.enumeration_error
        );
        assert!(uses.cwd.is_empty() && uses.fd.is_empty());
    }

    #[test]
    fn status_read_after_reap_requires_the_pid_to_be_gone() {
        let p = Proc::new();
        let holder = u32::MAX;
        p.process(holder, &p.lane.canonicalize().unwrap(), &[]);
        let view = ProcView::open(&p.proc_root).unwrap();
        let mut uses = p.scan();
        let status_error = || {
            let mut pending = None;
            remember_pid_error(
                &mut pending,
                "establish process identity",
                io::Error::from_raw_os_error(libc::ESRCH),
                true,
            );
            pending
        };
        finish_pid_scan(&view, holder - 1, &mut uses, status_error());
        assert!(uses.enumeration_error.is_none());
        assert_eq!(uses.cwd, [holder]);
        finish_pid_scan(&view, holder, &mut uses, status_error());
        assert!(uses.enumeration_error.is_some());
        assert_eq!(uses.cwd, [holder]);
    }

    #[test]
    fn own_uid_cwd_or_fd_inside_the_lane_is_named() {
        let p = Proc::new();
        p.process(901, &p.lane.canonicalize().unwrap(), &[]);
        p.process(902, Path::new("/"), &[&p.lane.canonicalize().unwrap()]);
        let uses = p.scan();
        assert_eq!(uses.cwd, vec![901]);
        assert_eq!(uses.fd, vec![902]);
    }

    #[test]
    fn own_uid_unexplained_permission_denied_is_an_incomplete_scan() {
        // Entry (cwd) is owned by the caller, so the kernel policy cannot
        // explain the EACCES on fd/: it must refuse, not excuse.
        let p = Proc::new();
        let dir = p.process(903, Path::new("/"), &[]);
        std::fs::set_permissions(dir.join("fd"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let uses = p.scan();
        std::fs::set_permissions(dir.join("fd"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            uses.enumeration_error.is_some(),
            "unexplained EACCES on an own-uid process was excused"
        );
    }

    #[test]
    fn hidepid_hidden_view_is_refused() {
        let p = Proc::new();
        let canon = p.proc_root.canonicalize().unwrap();
        p.mountinfo(&canon, "rw,hidepid=2");
        p.refused("hidepid");
    }

    #[test]
    fn non_canonical_or_other_pid2_namespace_link_is_refused() {
        for bad in [
            "pid:[042]",
            "pid:[0]",
            "net:[42]",
            "pid:[43]",
            "garbage",
            "pid:[42]x",
        ] {
            let p = Proc::new();
            p.relink("2/ns/pid", bad);
            let uses = p.scan();
            assert!(
                uses.enumeration_error.is_some(),
                "PID 2 link {bad:?} was accepted"
            );
        }
    }

    #[test]
    fn caller_namespace_link_must_parse() {
        for bad in ["garbage", "pid:[0]", "pid:[042]"] {
            let p = Proc::new();
            p.relink("self/ns/pid", bad);
            assert!(p.scan().enumeration_error.is_some(), "caller link {bad:?}");
        }
    }

    #[test]
    fn pid2_must_be_kthreadd() {
        let p = Proc::new();
        p.kthreadd(0); // no PF_KTHREAD
        p.refused("kthreadd");
        let p = Proc::new();
        std::fs::write(
            p.proc_root.join("2/stat"),
            "2 (bash) S 0 0 0 0 -1 2097152 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        p.refused("kthreadd");
    }

    #[test]
    fn nspid_proof_for_an_empty_pid2_link() {
        // The synthetic seam cannot make an empty symlink, so the empty-link
        // branch is driven through its two decisions directly.
        assert!(status_has_single_nspid("NSpid:\t7\n"));
        assert!(!status_has_single_nspid("NSpid:\t7\t1\n"));
        assert!(!status_has_single_nspid("NSpid:\t7\t3\t1\n"));
        assert!(!status_has_single_nspid(""));
    }
}

/// CAD-1209: a process the kernel hid from this caller and
/// `policy_denies_read` excused is named in the scan result, so finish can
/// report it instead of tolerating it silently.
#[cfg(all(test, target_os = "linux"))]
mod cad1209_excused_report {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn fixture(root: &Path) -> (PathBuf, PathBuf) {
        let (proc_root, lane) = (root.join("proc"), root.join("lane"));
        std::fs::create_dir_all(&lane).unwrap();
        std::fs::create_dir_all(proc_root.join("self/ns")).unwrap();
        std::fs::create_dir_all(proc_root.join("2/ns")).unwrap();
        let canon = proc_root.canonicalize().unwrap();
        std::fs::write(
            proc_root.join("self/mountinfo"),
            format!(
                "1 23 0:55 / {} rw,nosuid,nodev,noexec,relatime - proc proc rw\n",
                canon.display()
            ),
        )
        .unwrap();
        std::fs::write(proc_root.join("self/kernel-release"), "7.0.0\n").unwrap();
        std::fs::write(
            proc_root.join("2/stat"),
            "2 (kthreadd) S 0 0 0 0 -1 2097152 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        symlink("pid:[42]", proc_root.join("self/ns/pid")).unwrap();
        symlink("pid:[42]", proc_root.join("2/ns/pid")).unwrap();
        std::fs::write(
            proc_root.join("self/status"),
            "Name:\tt\nState:\tR (running)\nNSpid:\t7\nCapPrm:\t0000000000000000\n",
        )
        .unwrap();
        process(&proc_root, 2, "0000000000000000");
        (proc_root, lane)
    }

    fn process(proc_root: &Path, pid: u32, cap_prm: &str) -> PathBuf {
        let dir = proc_root.join(pid.to_string());
        std::fs::create_dir_all(dir.join("fd")).unwrap();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        std::fs::write(
            dir.join("status"),
            format!(
                "Name:\tfixture\nState:\tS (sleeping)\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\nGroups:\t{gid}\nCapEff:\t0000000000000000\nCapPrm:\t{cap_prm}\n"
            ),
        )
        .unwrap();
        symlink("/", dir.join("cwd")).unwrap();
        dir
    }

    #[test]
    fn a_policy_hidden_process_is_named_and_the_scan_stays_complete() {
        let root = tempfile::Builder::new()
            .prefix("c1209u-")
            .tempdir_in("/tmp")
            .unwrap();
        let (proc_root, lane) = fixture(root.path());
        // Capabilities the caller lacks make its fd/ directory unreadable
        // by policy; an ordinary process beside it is simply scanned.
        let hidden = process(&proc_root, 910, "000000000000ffff");
        process(&proc_root, 911, "0000000000000000");
        std::fs::set_permissions(hidden.join("fd"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let uses = process_use_under_from_proc_root(&lane, &proc_root).unwrap();
        std::fs::set_permissions(hidden.join("fd"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        assert!(
            uses.enumeration_error.is_none(),
            "{:?}",
            uses.enumeration_error
        );
        assert_eq!(uses.excused, vec![910]);
    }
}

/// CAD-1558 reviewer-written refusal acceptance check for the fd re-read
/// bound in `inspect_pid`, driven through `process_use_under_from_proc_root`
/// (the real guard). A fd link that stays unreadable while its entry is
/// present, or any other unexplained read error, keeps the scan incomplete;
/// a holder beside it is still named. The transient case (a link that
/// vanishes once and then resolves) needs a race between two syscalls and
/// cannot be produced deterministically from a synthetic tree.
#[cfg(all(test, target_os = "linux"))]
mod cad1558_acceptance {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{Duration, Instant};

    fn fixture(root: &Path) -> (PathBuf, PathBuf) {
        let (proc_root, lane) = (root.join("proc"), root.join("lane"));
        std::fs::create_dir_all(&lane).unwrap();
        std::fs::create_dir_all(proc_root.join("self/ns")).unwrap();
        std::fs::create_dir_all(proc_root.join("2/ns")).unwrap();
        let canon = proc_root.canonicalize().unwrap();
        std::fs::write(
            proc_root.join("self/mountinfo"),
            format!(
                "1 23 0:55 / {} rw,nosuid,nodev,noexec,relatime - proc proc rw\n",
                canon.display()
            ),
        )
        .unwrap();
        std::fs::write(proc_root.join("self/kernel-release"), "7.0.0\n").unwrap();
        std::fs::write(
            proc_root.join("2/stat"),
            "2 (kthreadd) S 0 0 0 0 -1 2097152 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        symlink("pid:[42]", proc_root.join("self/ns/pid")).unwrap();
        symlink("pid:[42]", proc_root.join("2/ns/pid")).unwrap();
        std::fs::write(
            proc_root.join("self/status"),
            "Name:\tt\nState:\tR (running)\nNSpid:\t7\nCapPrm:\t0000000000000000\n",
        )
        .unwrap();
        process(&proc_root, 2);
        (proc_root, lane)
    }

    /// An own-uid, live (`S`) process with an empty fd directory.
    fn process(proc_root: &Path, pid: u32) -> PathBuf {
        let dir = proc_root.join(pid.to_string());
        std::fs::create_dir_all(dir.join("fd")).unwrap();
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        std::fs::write(
            dir.join("status"),
            format!(
                "Name:\tfixture\nState:\tS (sleeping)\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\nGroups:\t{gid}\nCapEff:\t0000000000000000\nCapPrm:\t0000000000000000\n"
            ),
        )
        .unwrap();
        symlink("/", dir.join("cwd")).unwrap();
        dir
    }

    fn root() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("c1558u-")
            .tempdir_in("/tmp")
            .unwrap()
    }

    #[test]
    fn unreadable_fd_link_refuses_and_a_holder_is_still_named() {
        let root = root();
        let (proc_root, lane) = fixture(root.path());
        let holder = process(&proc_root, 921);
        symlink(lane.canonicalize().unwrap(), holder.join("fd/3")).unwrap();
        // A regular file where the fd link should be: readlink fails with
        // EINVAL, an error no policy explains.
        let bad = process(&proc_root, 920);
        std::fs::write(bad.join("fd/3"), "").unwrap();
        let uses = process_use_under_from_proc_root(&lane, &proc_root).unwrap();
        let err = uses.enumeration_error.expect("scan must be incomplete");
        assert!(
            err.contains("inspect file descriptor for process 920"),
            "{err}"
        );
        assert_eq!(uses.fd, vec![921]);

        std::fs::remove_dir_all(&bad).unwrap();
        let uses = process_use_under_from_proc_root(&lane, &proc_root).unwrap();
        assert!(
            uses.enumeration_error.is_none(),
            "{:?}",
            uses.enumeration_error
        );
        assert_eq!(uses.fd, vec![921]);
    }

    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The kernel's own "readlink ENOENT, lstat Ok" pair, persistently:
    /// after `unshare(CLONE_NEWPID)` and before any child is forked,
    /// `/proc/<pid>/ns/pid_for_children` has no reaper to name. A fake
    /// pid's `fd` directory points at that real `ns` directory, so every
    /// bounded re-read sees exactly what a vanishing fd link gives.
    #[test]
    fn persistently_vanishing_fd_link_refuses_after_bounded_rereads() {
        let restricted =
            std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
                .map(|value| value.trim() == "1")
                .unwrap_or(false);
        if restricted {
            // Unprivileged CLONE_NEWPID is refused on this kernel (Ubuntu
            // 24.04 default); the case runs wherever the kernel allows it.
            eprintln!("cad1558: unprivileged pid namespaces restricted; case not run");
            return;
        }
        let child = Child(
            std::process::Command::new("/usr/bin/unshare")
                .args(["-U", "-r", "-p", "/bin/sleep", "60"])
                .stdin(std::process::Stdio::null())
                .spawn()
                .expect("spawn unshare for a reaperless pid namespace"),
        );
        let ns = PathBuf::from(format!("/proc/{}/ns", child.0.id()));
        let link = ns.join("pid_for_children");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let vanished = matches!(
                std::fs::read_link(&link),
                Err(ref e) if e.kind() == io::ErrorKind::NotFound
            ) && std::fs::symlink_metadata(&link).is_ok();
            if vanished {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "pid_for_children never became a vanishing link"
            );
            std::thread::sleep(Duration::from_millis(20));
        }

        let root = root();
        let (proc_root, lane) = fixture(root.path());
        let holder = process(&proc_root, 921);
        symlink(lane.canonicalize().unwrap(), holder.join("fd/3")).unwrap();
        let vanishing = process(&proc_root, 922);
        std::fs::remove_dir(vanishing.join("fd")).unwrap();
        symlink(&ns, vanishing.join("fd")).unwrap();
        let uses = process_use_under_from_proc_root(&lane, &proc_root).unwrap();
        let err = uses.enumeration_error.expect("scan must be incomplete");
        assert!(
            err.contains("inspect file descriptor for process 922")
                && err.contains("No such file or directory"),
            "{err}"
        );
        assert_eq!(uses.fd, vec![921]);
        drop(child);
    }
}

/// CAD-1845 reviewer-written acceptance check (cc13-rev-spec) for the
/// EACCES answer on a namespace link. The real guard
/// (`ProcView::validate_completeness` through `read_namespace_link`) runs
/// unchanged; the only seam is the kernel's own seccomp user notification
/// on `readlinkat`: a supervisor thread answers the targeted link's read
/// with a chosen errno and lets every other read continue to the kernel.
/// The filter sits on one worker thread of a re-executed test process, so
/// it never reaches another test.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod cad1845_acceptance {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use tempfile::{Builder, TempDir};

    const ISOLATED: &str = "CADENCE_CAD1845_ACCEPT_ISOLATED";
    const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;

    struct Outcome {
        result: std::result::Result<(), String>,
        seen: Vec<String>,
        injected: Vec<String>,
    }

    /// Only `readlinkat` with the 64-byte buffer `read_namespace_link`
    /// uses is sent to the supervisor; everything else is allowed.
    fn install_listener() -> OwnedFd {
        let stmt = |code: u16, k: u32| libc::sock_filter {
            code,
            jt: 0,
            jf: 0,
            k,
        };
        let jeq = |k: u32, jt: u8, jf: u8| libc::sock_filter {
            code: 0x05 | 0x10, // BPF_JMP | BPF_JEQ | BPF_K
            jt,
            jf,
            k,
        };
        let load = 0x20; // BPF_LD | BPF_W | BPF_ABS
        let ret = 0x06; // BPF_RET | BPF_K
        let mut filter = [
            stmt(load, 4), // seccomp_data.arch
            jeq(AUDIT_ARCH_X86_64, 0, 4),
            stmt(load, 0), // seccomp_data.nr
            jeq(libc::SYS_readlinkat as u32, 0, 2),
            stmt(load, 40), // low word of args[3] (bufsiz)
            jeq(64, 1, 0),
            stmt(ret, libc::SECCOMP_RET_ALLOW),
            stmt(ret, libc::SECCOMP_RET_USER_NOTIF),
        ];
        let prog = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        unsafe {
            assert_eq!(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0), 0);
            let fd = libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER,
                &prog as *const libc::sock_fprog,
            );
            assert!(fd >= 0, "seccomp listener: {}", io::Error::last_os_error());
            OwnedFd::from_raw_fd(fd as i32)
        }
    }

    fn supervise(
        listener: &OwnedFd,
        target: Option<&str>,
        errno: i32,
        stop: &AtomicBool,
        seen: &Mutex<Vec<String>>,
        injected: &Mutex<Vec<String>>,
    ) {
        loop {
            let mut pfd = libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
            if ready == 0 {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                continue;
            }
            if ready < 0 || pfd.revents & libc::POLLIN == 0 {
                return;
            }
            let mut req: libc::seccomp_notif = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::ioctl(
                    listener.as_raw_fd(),
                    libc::SECCOMP_IOCTL_NOTIF_RECV,
                    &mut req,
                )
            } != 0
            {
                continue;
            }
            let path =
                std::fs::read_link(format!("/proc/{}/fd/{}", req.pid, req.data.args[0] as i32))
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
            seen.lock().unwrap().push(path.clone());
            let mut resp: libc::seccomp_notif_resp = unsafe { std::mem::zeroed() };
            resp.id = req.id;
            if target.is_some_and(|suffix| path.ends_with(suffix)) {
                resp.error = -errno;
                injected.lock().unwrap().push(path);
            } else {
                resp.flags = libc::SECCOMP_USER_NOTIF_FLAG_CONTINUE as u32;
            }
            let sent =
                unsafe { libc::ioctl(listener.as_raw_fd(), libc::SECCOMP_IOCTL_NOTIF_SEND, &resp) };
            assert_eq!(sent, 0, "notif send: {}", io::Error::last_os_error());
        }
    }

    /// Runs the real completeness proof over `root`, answering the read of
    /// the link whose held path ends with `target` with `errno`.
    fn validate(root: &Path, target: Option<String>, errno: i32) -> Outcome {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let injected = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel::<OwnedFd>();
        let supervisor = {
            let (seen, injected, stop) = (seen.clone(), injected.clone(), stop.clone());
            std::thread::spawn(move || {
                if let Ok(listener) = rx.recv() {
                    supervise(&listener, target.as_deref(), errno, &stop, &seen, &injected);
                }
            })
        };
        let root = root.to_path_buf();
        let result = std::thread::spawn(move || {
            let view = ProcView::open(&root).map_err(|error| error.to_string())?;
            tx.send(install_listener()).unwrap();
            view.validate_completeness()
                .map_err(|error| error.to_string())
        })
        .join()
        .unwrap();
        stop.store(true, Ordering::SeqCst);
        supervisor.join().unwrap();
        let seen = seen.lock().unwrap().clone();
        let injected = injected.lock().unwrap().clone();
        Outcome {
            result,
            seen,
            injected,
        }
    }

    /// A synthetic view that completes cleanly; every link in it is owned
    /// by the caller.
    fn synthetic() -> (TempDir, PathBuf) {
        let root = Builder::new().prefix("c1845u-").tempdir_in("/tmp").unwrap();
        let proc_root = root.path().join("proc");
        std::fs::create_dir_all(proc_root.join("self/ns")).unwrap();
        std::fs::create_dir_all(proc_root.join("2/ns")).unwrap();
        let canon = proc_root.canonicalize().unwrap();
        std::fs::write(
            proc_root.join("self/mountinfo"),
            format!(
                "1 23 0:55 / {} rw,nosuid,nodev,noexec,relatime - proc proc rw\n",
                canon.display()
            ),
        )
        .unwrap();
        std::fs::write(proc_root.join("self/kernel-release"), "7.0.0\n").unwrap();
        std::fs::write(
            proc_root.join("2/stat"),
            "2 (kthreadd) S 0 0 0 0 -1 2097152 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
        )
        .unwrap();
        symlink("pid:[42]", proc_root.join("self/ns/pid")).unwrap();
        symlink("pid:[42]", proc_root.join("2/ns/pid")).unwrap();
        std::fs::write(
            proc_root.join("self/status"),
            "Name:\tt\nState:\tR (running)\nNSpid:\t7\nCapPrm:\t0000000000000000\n",
        )
        .unwrap();
        (root, proc_root)
    }

    fn refused(outcome: &Outcome, case: &str, expect: &[&str]) {
        assert!(
            !outcome.injected.is_empty(),
            "{case}: the targeted link was never read (seen {:?})",
            outcome.seen
        );
        let error = outcome
            .result
            .as_ref()
            .err()
            .unwrap_or_else(|| panic!("{case}: accepted; seen {:?}", outcome.seen));
        for part in expect {
            assert!(
                error.contains(part),
                "{case}: expected {part:?} in {error:?}"
            );
        }
    }

    fn link_owner(path: &str) -> Option<u32> {
        std::fs::symlink_metadata(path).ok().map(|meta| meta.uid())
    }

    #[test]
    fn cad1845_namespace_link_refusals() {
        if std::env::var_os(ISOLATED).is_none() {
            let name = module_path!().split_once("::").unwrap().1.to_string()
                + "::cad1845_namespace_link_refusals";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name, "--test-threads", "1", "--nocapture"])
                .env(ISOLATED, "1")
                .output()
                .unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(out.status.success(), "{text}");
            assert!(text.contains("1 passed"), "{text}");
            return;
        }
        let euid = unsafe { libc::geteuid() };
        let pid2 = Some("/2/ns/pid".to_string());

        // 0. The seam itself changes nothing: an uninjected synthetic view
        // completes and both namespace links pass through the supervisor.
        let (_keep, root) = synthetic();
        let base = validate(&root, None, 0);
        assert!(base.result.is_ok(), "{:?}", base.result);
        assert!(
            base.seen.iter().any(|p| p.ends_with("/self/ns/pid"))
                && base.seen.iter().any(|p| p.ends_with("/2/ns/pid")),
            "supervisor did not see both links: {:?}",
            base.seen
        );

        // 1. EACCES on a PID 2 link the caller owns is not the CAD-1196
        // answer: it refuses.
        assert_eq!(
            link_owner(root.join("2/ns/pid").to_str().unwrap()),
            Some(euid)
        );
        let own = validate(&root, pid2.clone(), libc::EACCES);
        refused(
            &own,
            "own-uid EACCES on 2/ns/pid",
            &["2/ns/pid", "Permission denied"],
        );

        // 2. The caller's own link unreadable refuses.
        let me = validate(&root, Some("/self/ns/pid".into()), libc::EACCES);
        refused(&me, "EACCES on self/ns/pid", &["self/ns/pid"]);

        // 3. Any other errno on PID 2's link refuses.
        for errno in [libc::EIO, libc::EPERM, libc::ENOENT] {
            let other = validate(&root, pid2.clone(), errno);
            refused(&other, &format!("errno {errno} on 2/ns/pid"), &["2/ns/pid"]);
        }

        // 4-6. The real /proc, where PID 2's link is root's (foreign to a
        // non-root caller). Driven wherever the uninjected proof completes;
        // a container whose PID 2 is not kthreadd cannot reach the link.
        let real = Path::new("/proc");
        let base = validate(real, None, 0);
        let foreign = link_owner("/proc/2/ns/pid").is_some_and(|uid| uid != euid);
        if let Err(reason) = &base.result {
            eprintln!(
                "cad1845: real /proc proof does not complete here ({reason}); cases 4-6 not run"
            );
            return;
        }
        // 4. A foreign link answering EACCES is the accepted residual: the
        // proof completes through the kthreadd + NSpid path.
        if foreign {
            let excused = validate(real, pid2.clone(), libc::EACCES);
            assert!(!excused.injected.is_empty(), "{:?}", excused.seen);
            assert!(excused.result.is_ok(), "{:?}", excused.result);
        }
        // 5. A foreign link answering any other errno still refuses.
        for errno in [libc::EIO, libc::EPERM] {
            let other = validate(real, pid2.clone(), errno);
            refused(
                &other,
                &format!("real errno {errno} on 2/ns/pid"),
                &["2/ns/pid"],
            );
        }
        // 6. The caller's own link made foreign (non-dumpable: the kernel
        // then reports root as its owner) and unreadable still refuses: an
        // excused None for the caller proves nothing.
        assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) }, 0);
        let self_link = format!("/proc/{}/ns/pid", std::process::id());
        let self_foreign = link_owner(&self_link).is_some_and(|uid| uid != euid);
        let me = validate(
            real,
            Some(format!("/{}/ns/pid", std::process::id())),
            libc::EACCES,
        );
        assert_eq!(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) }, 0);
        // Root owns every link, so there the own-uid refusal answers instead.
        assert!(
            self_foreign || euid == 0,
            "non-dumpable self link still owned by caller"
        );
        let expect = if self_foreign {
            "own pid namespace"
        } else {
            "self/ns/pid"
        };
        refused(&me, "EACCES on a foreign self/ns/pid", &[expect]);
    }
}

/// CAD-1967: the frozen-ABI list is an allowlist, so an unlisted kernel
/// must keep failing closed. `6.18` is listed because the InstaBox CI
/// kernel presents the same proof inputs as the supported `7.0` runner
/// (kthreadd PID 2 with PF_KTHREAD and PPid 0, one full procfs root, the
/// same ns links), and its only extra submount is under `/proc/sys`,
/// which `sensitive_proc_submount` deliberately does not treat as
/// sensitive. The neighbouring versions stay refused.
#[cfg(target_os = "linux")]
#[test]
fn frozen_kernel_abi_accepts_the_listed_kernels_and_refuses_the_rest() {
    for release in [
        "5.15.0-91-generic",
        "6.17.0-1008-azure",
        "6.18.54-instabox",
        "7.0.0-1017-azure",
    ] {
        assert!(supported_kernel_abi(release), "{release}");
    }
    for release in [
        "5.4.0-150-generic",
        "6.16.0-1008-azure",
        "6.19.0-1008-azure",
        "garbage",
        "",
        "6",
        "6.x.1",
    ] {
        assert!(!supported_kernel_abi(release), "{release}");
    }
}

/// CAD-2915 independent acceptance check for the Linux `do_exit()` TOCTOU on
/// `/proc/<pid>/fd` `PermissionDenied` (`EACCES`): only a process confirmed dead
/// (`Z`/`X`) or gone on re-check resolves cleanly, while any still-live
/// own-UID process with unexplained `PermissionDenied` on `fd/` or `status`
/// still refuses deletion and any lane holder is still named.
#[cfg(all(test, target_os = "linux"))]
mod cad2915_acceptance {
    use super::*;
    use std::ffi::CString;
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use tempfile::{Builder, TempDir};

    struct ModeGuard {
        path: PathBuf,
        restore: u32,
    }

    impl ModeGuard {
        fn lock(path: PathBuf, mode: u32, restore: u32) -> Self {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            Self { path, restore }
        }
    }

    impl Drop for ModeGuard {
        fn drop(&mut self) {
            let _ =
                std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.restore));
        }
    }

    fn write_fifo_once(path: &Path, payload: &str, cancel: &AtomicBool) -> io::Result<()> {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        file.write_all(payload.as_bytes())?;
        drop(file);
        Ok(())
    }

    fn wait_for_close_nowrite(
        inotify_fd: &OwnedFd,
        wd: libc::c_int,
        cancel: &AtomicBool,
    ) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for FIFO reader close (IN_CLOSE_NOWRITE)",
                ));
            }
            let timeout_ms = i32::try_from(remaining.as_millis().max(1)).unwrap_or(i32::MAX);
            let mut pfd = libc::pollfd {
                fd: inotify_fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to one initialized `pollfd` valid for the call.
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for FIFO reader close (IN_CLOSE_NOWRITE)",
                ));
            }
            if (pfd.revents & libc::POLLIN) == 0 {
                return Err(io::Error::other(format!(
                    "inotify poll returned unexpected revents: {:#x}",
                    pfd.revents
                )));
            }
            let mut buf = [0u8; 1024];
            // SAFETY: `buf` is a writable stack buffer of `buf.len()` bytes for `inotify_fd`.
            let n =
                unsafe { libc::read(inotify_fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            let n = n as usize;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "inotify fd reached unexpected EOF",
                ));
            }
            let hdr_size = std::mem::size_of::<libc::inotify_event>();
            let mut offset = 0usize;
            while offset + hdr_size <= n {
                // SAFETY: `offset + hdr_size <= n` guarantees `buf[offset..]` holds one `inotify_event`.
                let event = unsafe {
                    std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<libc::inotify_event>())
                };
                if (event.mask & (libc::IN_Q_OVERFLOW | libc::IN_IGNORED)) != 0 {
                    return Err(io::Error::other(format!(
                        "inotify watch lost event or was removed: {:#x}",
                        event.mask
                    )));
                }
                if event.wd == wd && (event.mask & libc::IN_CLOSE_NOWRITE) != 0 {
                    return Ok(());
                }
                offset += hdr_size + event.len as usize;
            }
        }
    }

    struct FifoStatusWriter {
        path: PathBuf,
        cancel: Arc<AtomicBool>,
        done_rx: mpsc::Receiver<()>,
        handle: Option<std::thread::JoinHandle<io::Result<()>>>,
    }

    impl FifoStatusWriter {
        fn spawn(path: PathBuf, first: String, second: String) -> Self {
            let c_path = CString::new(path.as_os_str().as_bytes())
                .expect("FIFO status path contains interior NUL");
            // SAFETY: `inotify_init1` takes flags only and returns a new fd or -1.
            let raw_inotify = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
            assert!(
                raw_inotify >= 0,
                "inotify_init1 failed: {}",
                io::Error::last_os_error()
            );
            // SAFETY: `raw_inotify` is a newly opened fd owned exclusively by `inotify_fd`.
            let inotify_fd = unsafe { OwnedFd::from_raw_fd(raw_inotify) };
            // SAFETY: `inotify_fd` is open and `c_path` is a valid NUL-terminated path.
            let wd = unsafe {
                libc::inotify_add_watch(
                    inotify_fd.as_raw_fd(),
                    c_path.as_ptr(),
                    libc::IN_CLOSE_NOWRITE,
                )
            };
            assert!(
                wd >= 0,
                "inotify_add_watch failed: {}",
                io::Error::last_os_error()
            );

            let cancel = Arc::new(AtomicBool::new(false));
            let (done_tx, done_rx) = mpsc::channel();
            let thread_path = path.clone();
            let thread_cancel = Arc::clone(&cancel);
            let handle = std::thread::spawn(move || -> io::Result<()> {
                let _watch_fd = inotify_fd;
                write_fifo_once(&thread_path, &first, &thread_cancel)?;
                wait_for_close_nowrite(&_watch_fd, wd, &thread_cancel)?;
                write_fifo_once(&thread_path, &second, &thread_cancel)?;
                let _ = done_tx.send(());
                Ok(())
            });
            Self {
                path,
                cancel,
                done_rx,
                handle: Some(handle),
            }
        }

        fn finish(mut self) {
            match self.done_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("FIFO status writer did not complete both reads within 5s");
                }
            }
            let res = self
                .handle
                .take()
                .expect("writer handle present")
                .join()
                .expect("FIFO status writer thread panicked");
            res.expect("FIFO status writer failed");
        }
    }

    impl Drop for FifoStatusWriter {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                self.cancel.store(true, Ordering::Release);
                let unblock = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&self.path);
                // Close the non-blocking reader immediately so both a blocked
                // O_WRONLY open and an IN_CLOSE_NOWRITE wait wake before join.
                drop(unblock);
                let _ = handle.join();
            }
        }
    }

    struct Fixture {
        _root: TempDir,
        proc_root: PathBuf,
        lane: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = Builder::new().prefix("c2915u-").tempdir_in("/tmp").unwrap();
            let proc_root = root.path().join("proc");
            let lane = root.path().join("lane");
            std::fs::create_dir_all(&lane).unwrap();
            std::fs::create_dir_all(proc_root.join("self/ns")).unwrap();
            std::fs::create_dir_all(proc_root.join("2/ns")).unwrap();
            let canon = proc_root.canonicalize().unwrap();
            std::fs::write(
                proc_root.join("self/mountinfo"),
                format!(
                    "1 23 0:55 / {} rw,nosuid,nodev,noexec,relatime - proc proc rw\n",
                    canon.display()
                ),
            )
            .unwrap();
            std::fs::write(proc_root.join("self/kernel-release"), "7.0.0\n").unwrap();
            std::fs::write(
                proc_root.join("2/stat"),
                "2 (kthreadd) S 0 0 0 0 -1 2097152 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
            )
            .unwrap();
            symlink("pid:[42]", proc_root.join("self/ns/pid")).unwrap();
            symlink("pid:[42]", proc_root.join("2/ns/pid")).unwrap();
            std::fs::write(
                proc_root.join("self/status"),
                "Name:\tt\nState:\tR (running)\nNSpid:\t7\nCapPrm:\t0000000000000000\n",
            )
            .unwrap();
            let fixture = Self {
                _root: root,
                proc_root,
                lane,
            };
            fixture.process(2, Path::new("/"), &[], "S (sleeping)");
            fixture
        }

        fn status_text(state: &str) -> String {
            let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
            format!(
                "Name:\tfixture\nState:\t{state}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\nGid:\t{gid}\t{gid}\t{gid}\t{gid}\nGroups:\t{gid}\nCapEff:\t0000000000000000\nCapPrm:\t0000000000000000\n"
            )
        }

        fn process(&self, pid: u32, cwd: &Path, fds: &[&Path], state: &str) -> PathBuf {
            let dir = self.proc_root.join(pid.to_string());
            std::fs::create_dir_all(dir.join("fd")).unwrap();
            std::fs::write(dir.join("status"), Self::status_text(state)).unwrap();
            symlink(cwd, dir.join("cwd")).unwrap();
            for (i, fd) in fds.iter().enumerate() {
                symlink(fd, dir.join("fd").join((3 + i).to_string())).unwrap();
            }
            dir
        }

        fn fifo_process(&self, pid: u32, cwd: &Path) -> PathBuf {
            let dir = self.proc_root.join(pid.to_string());
            std::fs::create_dir_all(dir.join("fd")).unwrap();
            symlink(cwd, dir.join("cwd")).unwrap();
            let status_path = dir.join("status");
            let c_path = CString::new(status_path.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo failed: {}", io::Error::last_os_error());
            dir
        }

        fn lane_canon(&self) -> PathBuf {
            self.lane.canonicalize().unwrap()
        }

        fn scan(&self) -> ProcessUse {
            process_use_under_from_proc_root(&self.lane, &self.proc_root).unwrap()
        }
    }

    #[test]
    fn live_own_uid_unexplained_fd_eacces_refuses_and_keeps_sibling_holder() {
        let p = Fixture::new();
        let lane_canon = p.lane_canon();
        p.process(931, Path::new("/"), &[&lane_canon], "S (sleeping)");
        let live_eacces = p.process(930, Path::new("/"), &[], "S (sleeping)");
        let fd_guard = ModeGuard::lock(live_eacces.join("fd"), 0o000, 0o700);
        let uses = p.scan();
        drop(fd_guard);
        assert!(
            uses.enumeration_error.is_some(),
            "unexplained fd EACCES on live own-UID process must refuse"
        );
        assert!(
            uses.fd.contains(&931),
            "sibling lane holder must remain named: {:?}",
            uses.fd
        );
        assert!(
            !uses.excused.contains(&930),
            "live own-UID process must not be excused: {:?}",
            uses.excused
        );
    }

    #[test]
    fn live_own_uid_cwd_holder_with_fd_eacces_is_named_and_refuses() {
        let p = Fixture::new();
        let lane_canon = p.lane_canon();
        let cwd_holder = p.process(932, &lane_canon, &[], "S (sleeping)");
        let fd_guard = ModeGuard::lock(cwd_holder.join("fd"), 0o000, 0o700);
        let uses = p.scan();
        drop(fd_guard);
        assert!(
            uses.enumeration_error.is_some(),
            "live own-UID cwd holder with fd EACCES must refuse"
        );
        assert!(
            uses.cwd.contains(&932),
            "cwd lane holder must remain named: {:?}",
            uses.cwd
        );
        assert!(
            !uses.excused.contains(&932),
            "lane holder must not be excused: {:?}",
            uses.excused
        );
    }

    #[test]
    fn unreadable_status_eacces_refuses_and_is_never_policy_excused() {
        let p = Fixture::new();
        let status_eacces = p.process(933, Path::new("/"), &[], "S (sleeping)");
        let status_guard = ModeGuard::lock(status_eacces.join("status"), 0o000, 0o644);
        let uses = p.scan();
        drop(status_guard);
        assert!(
            uses.enumeration_error.is_some(),
            "EACCES on /proc/<pid>/status must refuse"
        );
        assert!(
            !uses.excused.contains(&933),
            "unreadable status must never be policy-excused: {:?}",
            uses.excused
        );
    }

    #[test]
    fn exiting_own_uid_becoming_zombie_on_recheck_resolves_cleanly_and_keeps_holder() {
        let p = Fixture::new();
        let lane_canon = p.lane_canon();
        p.process(935, Path::new("/"), &[&lane_canon], "S (sleeping)");
        let exiting = p.fifo_process(934, Path::new("/"));
        let fd_guard = ModeGuard::lock(exiting.join("fd"), 0o000, 0o700);
        let writer = FifoStatusWriter::spawn(
            exiting.join("status"),
            Fixture::status_text("S (sleeping)"),
            Fixture::status_text("Z (zombie)"),
        );
        let uses = p.scan();
        writer.finish();
        drop(fd_guard);
        assert!(
            uses.enumeration_error.is_none(),
            "confirmed zombie on re-check should resolve cleanly: {:?}",
            uses.enumeration_error
        );
        assert!(
            !uses.cwd.contains(&934) && !uses.fd.contains(&934) && !uses.excused.contains(&934),
            "exiting zombie pid must not appear in cwd/fd/excused: cwd={:?} fd={:?} excused={:?}",
            uses.cwd,
            uses.fd,
            uses.excused
        );
        assert_eq!(
            uses.fd,
            vec![935],
            "separate live lane holder must remain named"
        );
    }
}
