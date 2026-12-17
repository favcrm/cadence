use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Error, Result};

use super::super::attestation;
use super::super::docker::DockerClient;
use super::super::keys::OwnerSigner;
use super::super::measure;
use super::super::profile::LocalProfile;
use super::super::store::OwnerStore;
use super::super::strict;
use super::{handle_control, RuntimeOwnerService, OBSERVER_BUDGET};

/// Promote observing → ready after the measured observer's registry verifies,
/// then keep watching for drift.
pub(super) fn spawn_observer(
    listener: UnixListener,
    expectation: attestation::AttestationExpectation,
    store: Arc<OwnerStore>,
    profile: LocalProfile,
    runtime_id: String,
    generation: u64,
) {
    std::thread::spawn(move || {
        let first = attestation::collect_first(&listener, &expectation, &profile, OBSERVER_BUDGET);
        let (stream, observation) = match first {
            Ok(value) => value,
            Err(_) => {
                let _ = store.fence(&runtime_id, generation, "no verified registry observation");
                return;
            }
        };
        if measure::verify_material(&profile, expectation.node_pid).is_err() {
            let _ = store.fence(
                &runtime_id,
                generation,
                "installed runtime material mismatch",
            );
            return;
        }
        let receipt_id = uuid::Uuid::new_v4().to_string();
        let payload_json = match serde_json::to_string(&observation.payload) {
            Ok(json) => json,
            Err(_) => {
                let _ = store.fence(&runtime_id, generation, "observation encoding failed");
                return;
            }
        };
        if store
            .record_observation(
                &runtime_id,
                generation,
                &expectation.key,
                observation.counter,
                &observation.digest,
                &payload_json,
                &receipt_id,
            )
            .is_err()
        {
            let _ = store.fence(&runtime_id, generation, "observation record refused");
            return;
        }
        let approved = profile.registry().registry_digest.clone();
        if observation.stable_digest != approved
            || store
                .mark_ready(&runtime_id, generation, &observation.verified)
                .is_err()
        {
            let _ = store.fence(&runtime_id, generation, "registry readiness refused");
            return;
        }
        attestation::watch(stream, expectation, observation.digest, store, runtime_id);
    });
}

/// A kernel pid field: positive, within the kernel pid_max bound.
pub(super) fn peer_pid(m: &serde_json::Map<String, serde_json::Value>, key: &str) -> Result<u32> {
    let value = strict::positive_u64(m, key)?;
    if value > 4_194_304 {
        return Err(Error::rejected(format!("{key} is not a kernel pid")));
    }
    Ok(value as u32)
}

pub(super) fn is_agent_uid(value: &str) -> bool {
    match value.strip_prefix("agt-") {
        Some(rest) => rest.len() == 32 && strict::is_lower_hex(rest, 32),
        None => false,
    }
}

// ─────────────────────── run dirs and the root CLI ───────────────────────

pub(super) fn ensure_run_dirs(profile: &LocalProfile) -> Result<()> {
    let gid = profile.supervisor().gid;
    let run = profile.run_dir();
    for (dir, mode) in [
        (run.to_path_buf(), 0o750u32),
        (run.join("runtimes"), 0o750),
        (run.join("broker"), 0o770),
        (run.join("supervisor"), 0o770),
    ] {
        std::fs::create_dir_all(&dir)
            .map_err(|_| Error::internal("owner run directory cannot be created"))?;
        let meta = std::fs::symlink_metadata(&dir)
            .map_err(|_| Error::internal("owner run directory unreadable"))?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(Error::rejected(
                "owner run directory must be a real directory",
            ));
        }
        set_owner_mode(&dir, 0, gid, mode)?;
    }
    Ok(())
}

pub(super) fn set_owner_mode(path: &Path, uid: u32, gid: u32, mode: u32) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| Error::internal("path is not a C string"))?;
    if unsafe { libc::chown(c.as_ptr(), uid, gid) } != 0 {
        return Err(Error::internal("cannot set owner on owner path"));
    }
    let mut perms = std::fs::metadata(path)
        .map_err(|_| Error::internal("owner path metadata unreadable"))?
        .permissions();
    perms.set_mode(mode);
    std::fs::set_permissions(path, perms)
        .map_err(|_| Error::internal("cannot set mode on owner path"))?;
    Ok(())
}

pub(super) fn bind_control(profile: &LocalProfile) -> Result<UnixListener> {
    let path = profile.control_socket();
    if path.exists() {
        let meta = std::fs::symlink_metadata(path)
            .map_err(|_| Error::internal("control socket metadata unreadable"))?;
        if !meta.file_type().is_socket() || meta.uid() != 0 {
            return Err(Error::rejected(
                "control socket path is not a stale root socket",
            ));
        }
        std::fs::remove_file(path)
            .map_err(|_| Error::internal("stale control socket cannot be replaced"))?;
    }
    let listener =
        UnixListener::bind(path).map_err(|_| Error::internal("control socket cannot be bound"))?;
    // Root owner + the configured supervisor *group* may connect (0660);
    // kernel uid/exe/enrollment admission is still exact per method, and no
    // guest has this group or a mount of the socket.
    set_owner_mode(path, 0, profile.supervisor().gid, 0o660)?;
    Ok(listener)
}

pub(super) fn boot_id() -> Result<String> {
    let value = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .map_err(|_| Error::rejected("kernel boot id is unavailable"))?;
    let value = value.trim().to_string();
    if !strict::is_uuid(&value) {
        return Err(Error::rejected("kernel boot id is malformed"));
    }
    Ok(value)
}

/// `cadence-runtime-owner [--config <absolute path>] [--check]`
pub(crate) fn run_cli() -> i32 {
    match run_cli_inner() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("cadence-runtime-owner: {}", e);
            1
        }
    }
}

fn run_cli_inner() -> Result<i32> {
    let euid = crate::fd_fs::geteuid();
    if euid != 0 {
        return Err(Error::rejected(
            "cadence-runtime-owner must run as root (uid 0)",
        ));
    }
    let mut config: Option<PathBuf> = None;
    let mut check = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                let value = args
                    .next()
                    .ok_or_else(|| Error::usage("--config requires an absolute path"))?;
                config = Some(PathBuf::from(value));
            }
            "--check" => check = true,
            "--help" | "-h" => {
                println!(
                    "cadence-runtime-owner [--config <absolute path>] [--check]\n\
                     Root-owned protected runtime authority (native-oci-agent/1).\n\
                     --config validates and uses that root-owned profile instead of\n\
                     /var/lib/cadence/runtime-owner/profile.json.\n\
                     --check validates the profile, state database, owner key and\n\
                     Docker engine, prints a JSON summary and exits."
                );
                return Ok(0);
            }
            other => {
                return Err(Error::usage(format!("unknown argument {other}")));
            }
        }
    }
    let profile = match &config {
        Some(path) => LocalProfile::load_from(path)?,
        None => LocalProfile::load_production()?,
    };
    let boot = boot_id()?;
    ensure_run_dirs(&profile)?;
    let store = Arc::new(OwnerStore::open(
        profile.state_dir(),
        profile.workspace_id(),
        profile.database_epoch(),
        &boot,
    )?);
    super::super::store::verify_private_file(store.path())?;
    let signer = OwnerSigner::load(&profile)?;
    let docker = DockerClient::new(profile.docker_socket());
    docker.ping()?;
    let service = Arc::new(RuntimeOwnerService::new(
        profile.clone(),
        Arc::clone(&store),
        DockerClient::new(profile.docker_socket()),
        signer,
    )?);
    // Reconcile deterministic owned containers; failures leave obligations
    // non-executable rather than guessing.
    let reconcile = service.reconcile_owned();
    if check {
        println!(
            "{}",
            serde_json::json!({
                "v": 1,
                "profile_digest": profile.digest(),
                "workspace_id": profile.workspace_id(),
                "owner_epoch": store.owner_epoch()?,
                "database_epoch": store.database_epoch()?,
                "docker": "ok",
                "owner_key": "ok",
                "state_db": "ok",
                "reconcile": if reconcile.is_ok() { "ok" } else { "unconfirmed" },
            })
        );
        return Ok(0);
    }
    reconcile?;
    let listener = bind_control(&profile)?;
    println!(
        "{}",
        serde_json::json!({
            "v": 1,
            "ready": true,
            "control_socket": profile.control_socket().to_string_lossy(),
            "owner_epoch": store.owner_epoch()?,
        })
    );
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let service = Arc::clone(&service);
                std::thread::spawn(move || handle_control(service, stream));
            }
            Err(_) => continue,
        }
    }
    Ok(0)
}
