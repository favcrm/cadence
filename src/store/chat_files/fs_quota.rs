use super::*;

pub(super) fn read_workspace_blob(workspace_dir: &Path, file: &ChatFile) -> Result<Vec<u8>> {
    let digest = validated_digest(&file.sha256)?;
    let root = workspace_blob_dir(workspace_dir, false)?;
    let bytes = match root {
        Some(root) => read_verified_at(&root, digest, file.size)?,
        None => None,
    };
    bytes.ok_or_else(|| {
        Error::rejected(format!(
            "attachment '{}' is not readable — the retained blob is missing",
            file.id
        ))
    })
}

/// A directory descriptor pinned after a no-follow component walk. Every
/// workspace blob operation is relative to this handle, never its pathname.
pub(super) struct PinnedBlobDir {
    #[cfg(unix)]
    pub(super) dir: crate::fd_fs::DirFd,
}

#[cfg(unix)]
pub(super) fn open_or_create_child_dir(
    parent: &crate::fd_fs::DirFd,
    name: &std::ffi::CStr,
    create: bool,
    create_err: &str,
    unavailable_err: &str,
) -> Result<Option<crate::fd_fs::DirFd>> {
    match parent.open_child_dir(name) {
        Ok(child) => Ok(Some(child)),
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
            if !create {
                return Ok(None);
            }
            if let Err(mk_err) = parent.mkdir(name, 0o700) {
                if mk_err.raw_os_error() != Some(libc::EEXIST) {
                    return Err(Error::rejected(create_err));
                }
            }
            parent
                .open_child_dir(name)
                .map(Some)
                .map_err(|_| Error::rejected(unavailable_err))
        }
        Err(_) => Err(Error::rejected(unavailable_err)),
    }
}

/// Open the workspace and custody suffix without following any component.
/// The suffix is created only on the upload path; reads are strictly
/// non-creating. `None` means the workspace exists but the custody suffix
/// is genuinely absent.
pub(super) fn workspace_blob_dir(workspace: &Path, create: bool) -> Result<Option<PinnedBlobDir>> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        if !workspace.is_absolute() {
            return Err(Error::rejected("workspace custody path must be absolute"));
        }
        let mut current = crate::fd_fs::DirFd::open_root()
            .map_err(|_| Error::rejected("cannot open filesystem root for workspace custody"))?;
        let mut parts = Vec::new();
        for component in workspace.components() {
            match component {
                std::path::Component::Normal(name) => parts.push(name),
                std::path::Component::RootDir => {}
                _ => return Err(Error::rejected("workspace path is not normalized")),
            }
        }
        if parts.is_empty() {
            return Err(Error::rejected("workspace custody directory is invalid"));
        }
        for part in parts {
            let name = CString::new(part.as_bytes())
                .map_err(|_| Error::rejected("workspace path is invalid"))?;
            current = current.open_child_dir(&name).map_err(|_| {
                Error::rejected("workspace directory is missing, aliased, or unavailable")
            })?;
        }
        for child_name in [".cadence", CHAT_FILES_DIR] {
            let child = CString::new(child_name)
                .map_err(|_| Error::rejected("workspace custody directory is invalid"))?;
            let Some(next) = open_or_create_child_dir(
                &current,
                &child,
                create,
                "cannot create workspace chat custody directory",
                "workspace chat custody directory is aliased or unavailable",
            )?
            else {
                return Ok(None);
            };
            let stat = next.stat().map_err(|_| {
                Error::rejected(
                    "workspace custody directories must be owned by the daemon uid and not group/world writable",
                )
            })?;
            if stat.st_uid != crate::fd_fs::geteuid() || stat.st_mode & 0o022 != 0 {
                return Err(Error::rejected(
                    "workspace custody directories must be owned by the daemon uid and not group/world writable",
                ));
            }
            current = next;
        }
        if create {
            ensure_custody_gitignore(&current)?;
        }
        Ok(Some(PinnedBlobDir { dir: current }))
    }
    #[cfg(not(unix))]
    {
        let _ = (workspace, create);
        Err(Error::rejected(
            "descriptor-pinned workspace custody is unsupported on this platform",
        ))
    }
}

/// Open/create the operational users tree beneath the authoritative
/// workspace. Components are descriptor-walked without following symlinks;
/// the first-use ignore rule prevents user originals becoming tracked files.
pub(super) fn workspace_users_dir(workspace: &Path, create: bool) -> Result<Option<PinnedBlobDir>> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        if !workspace.is_absolute() {
            return Err(Error::rejected("operational workspace must be absolute"));
        }
        let mut current = crate::fd_fs::DirFd::open_root().map_err(|_| {
            Error::rejected("cannot open filesystem root for operational workspace")
        })?;
        let daemon_uid = crate::fd_fs::geteuid();
        for component in workspace.components() {
            let part = match component {
                std::path::Component::RootDir => continue,
                std::path::Component::Normal(part) => part,
                _ => return Err(Error::rejected("operational workspace is not normalized")),
            };
            let parent_stat = current.stat().map_err(|_| {
                Error::rejected(
                    "operational workspace parent has unsafe ownership or writable mode",
                )
            })?;
            if (parent_stat.st_uid != 0 && parent_stat.st_uid != daemon_uid)
                || (parent_stat.st_mode & 0o022 != 0 && parent_stat.st_mode & libc::S_ISVTX == 0)
            {
                return Err(Error::rejected(
                    "operational workspace parent has unsafe ownership or writable mode",
                ));
            }
            let name = CString::new(part.as_bytes())
                .map_err(|_| Error::rejected("operational workspace path is invalid"))?;
            let Some(next) = open_or_create_child_dir(
                &current,
                &name,
                create,
                "cannot create operational workspace root",
                "operational workspace is aliased or unavailable",
            )?
            else {
                return Ok(None);
            };
            current = next;
        }
        let workspace_stat = current.stat().map_err(|_| {
            Error::rejected(
                "operational workspace must be daemon-owned and not group/other writable",
            )
        })?;
        if workspace_stat.st_uid != daemon_uid || workspace_stat.st_mode & 0o022 != 0 {
            return Err(Error::rejected(
                "operational workspace must be daemon-owned and not group/other writable",
            ));
        }
        let Some(users) = open_or_create_child_dir(
            &current,
            c"users",
            create,
            "cannot create operational users directory",
            "operational users directory is aliased or unavailable",
        )?
        else {
            return Ok(None);
        };
        let stat = users.stat().map_err(|_| {
            Error::rejected("operational users directory must be daemon-owned and private")
        })?;
        if stat.st_uid != daemon_uid || stat.st_mode & 0o077 != 0 {
            return Err(Error::rejected(
                "operational users directory must be daemon-owned and private",
            ));
        }
        if create {
            ensure_custody_gitignore(&users)?;
        }
        Ok(Some(PinnedBlobDir { dir: users }))
    }
    #[cfg(not(unix))]
    {
        let _ = (workspace, create);
        Err(Error::rejected(
            "descriptor-pinned operational custody is unsupported on this platform",
        ))
    }
}

#[cfg(unix)]
pub(super) fn open_user_attachment_dir(
    users: &PinnedBlobDir,
    user_id: &str,
    thread_id: &str,
    attachment_id: &str,
    create: bool,
) -> Result<Option<PinnedBlobDir>> {
    if !valid_upload_account_id(user_id)
        || !valid_native_thread_id(thread_id)
        || !valid_id(attachment_id)
    {
        return Err(Error::rejected(
            "stored upload location fields are malformed",
        ));
    }
    let components = [user_id, "threads", thread_id, "uploads", attachment_id];
    let mut current = users
        .dir
        .try_clone()
        .map_err(|_| Error::rejected("cannot duplicate operational users directory"))?;
    let daemon_uid = crate::fd_fs::geteuid();
    for part in components {
        let name = std::ffi::CString::new(part)
            .map_err(|_| Error::rejected("stored upload path is malformed"))?;
        let Some(next) = open_or_create_child_dir(
            &current,
            &name,
            create,
            "cannot create private upload directory",
            "private upload path is aliased or unavailable",
        )?
        else {
            return Ok(None);
        };
        let stat = next
            .stat()
            .map_err(|_| Error::rejected("private upload path has unsafe ownership or mode"))?;
        if stat.st_uid != daemon_uid || stat.st_mode & 0o077 != 0 {
            return Err(Error::rejected(
                "private upload path has unsafe ownership or mode",
            ));
        }
        current = next;
    }
    Ok(Some(PinnedBlobDir { dir: current }))
}

#[cfg(not(unix))]
pub(super) fn open_user_attachment_dir(
    _users: &PinnedBlobDir,
    _user_id: &str,
    _thread_id: &str,
    _attachment_id: &str,
    _create: bool,
) -> Result<Option<PinnedBlobDir>> {
    Err(Error::rejected(
        "descriptor-pinned upload custody is unsupported",
    ))
}

#[cfg(target_os = "linux")]
pub(super) fn publish_attachment_at(
    stage: &PinnedStage,
    target: &PinnedBlobDir,
    name: &str,
) -> Result<()> {
    if sanitize_name(name)? != name {
        return Err(Error::rejected("host-validated upload filename changed"));
    }
    let name = std::ffi::CString::new(name)
        .map_err(|_| Error::rejected("host-validated upload filename is invalid"))?;
    target.dir.link_fd(&stage.file, &name).map_err(|err| {
        Error::rejected(format!(
            "cannot publish immutable upload without replacing an existing file: {err}"
        ))
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn publish_attachment_at(
    _stage: &PinnedStage,
    _target: &PinnedBlobDir,
    _name: &str,
) -> Result<()> {
    Err(Error::rejected(
        "anonymous immutable upload publication is unsupported",
    ))
}

#[cfg(unix)]
pub(super) fn read_user_attachment(workspace: &Path, file: &ChatFile) -> Result<Vec<u8>> {
    let user_id = file
        .user_id
        .as_deref()
        .ok_or_else(|| Error::rejected("new-format attachment has no account owner"))?;
    let thread_id = file
        .thread_id
        .as_deref()
        .ok_or_else(|| Error::rejected("new-format attachment has no conversation binding"))?;
    let users = workspace_users_dir(workspace, false)?
        .ok_or_else(|| Error::rejected("operational users directory is missing"))?;
    let dir = open_user_attachment_dir(&users, user_id, thread_id, &file.id, false)?
        .ok_or_else(|| Error::rejected("operational attachment directory is missing"))?;
    if sanitize_name(&file.name)? != file.name {
        return Err(Error::rejected("stored upload filename is malformed"));
    }
    let name = std::ffi::CString::new(file.name.as_str())
        .map_err(|_| Error::rejected("stored upload filename is malformed"))?;
    let opened = dir
        .dir
        .open_readonly_nofollow(&name)
        .map_err(|_| Error::rejected("operational attachment is missing or aliased"))?;
    let bytes = read_bounded_file(&opened, CHAT_FILE_MAX_BYTES)?;
    if bytes.is_empty() || bytes.len() as u64 != file.size || sha256_hex(&bytes) != file.sha256 {
        return Err(Error::rejected(
            "operational attachment failed size or digest verification",
        ));
    }
    Ok(bytes)
}

#[cfg(not(unix))]
pub(super) fn read_user_attachment(_workspace: &Path, _file: &ChatFile) -> Result<Vec<u8>> {
    Err(Error::rejected(
        "descriptor-pinned upload custody is unsupported",
    ))
}

/// The workspace is the tracker's git working tree: keep custody bytes out
/// of it with a `*` ignore rule inside the custody directory, written
/// through the pinned descriptor (never following a symlink). A missing
/// rule is created exclusively; an existing entry that is not exactly
/// `*` is replaced by an atomic rename of a fresh file in the same dir.
#[cfg(unix)]
pub(super) fn ensure_custody_gitignore(dir: &crate::fd_fs::DirFd) -> Result<()> {
    use std::io::{Read, Write};
    let err =
        |e: std::io::Error| Error::rejected(format!("cannot write the custody ignore rule: {e}"));
    // True when `.gitignore` is already exactly the `*` rule.
    let has_rule = || -> std::io::Result<bool> {
        let mut file = dir.open_readonly_nofollow(c".gitignore")?;
        let mut buf = Vec::new();
        // Bounded: the rule is two bytes; anything longer is rewritten.
        let ok = Read::take(&mut file, 16).read_to_end(&mut buf).is_ok();
        Ok(ok && (buf == b"*\n" || buf == b"*"))
    };
    match has_rule() {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        // ELOOP/other: a symlink or odd entry is replaced below by rename,
        // which never follows it.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ELOOP)) => {}
        Err(e) => return Err(err(e)),
    }
    // A unique temp name per call: concurrent first uploads must not
    // unlink or rename each other's file.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = std::ffi::CString::new(format!(
        ".gitignore.{}.{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ))
    .expect("no NUL in a formatted name");
    let written = (|| -> std::io::Result<()> {
        let mut file =
            dir.open_file_nofollow(&tmp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
        file.write_all(b"*\n")?;
        file.sync_all()?;
        dir.rename_child(&tmp, c".gitignore")?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = dir.unlink_child(&tmp);
        // A concurrent first upload may have installed the rule already.
        return if has_rule().unwrap_or(false) {
            Ok(())
        } else {
            Err(err(e))
        };
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn open_blob_at(root: &PinnedBlobDir, digest: &str) -> Result<Option<std::fs::File>> {
    let name =
        std::ffi::CString::new(digest).map_err(|_| Error::rejected("invalid retained digest"))?;
    match root.dir.open_readonly_nofollow(&name) {
        Ok(file) => Ok(Some(file)),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(None),
        Err(e) => Err(Error::rejected(format!(
            "workspace retained entry is invalid: {e}"
        ))),
    }
}

#[cfg(unix)]
pub(super) fn read_verified_at(
    root: &PinnedBlobDir,
    digest: &str,
    size: u64,
) -> Result<Option<Vec<u8>>> {
    let Some(file) = open_blob_at(root, digest)? else {
        return Ok(None);
    };
    let bytes = read_bounded_file(&file, CHAT_FILE_MAX_BYTES)?;
    if bytes.len() as u64 != size || sha256_hex(&bytes) != digest {
        return Err(Error::rejected(
            "the retained bytes failed their digest check — they no longer match the row",
        ));
    }
    Ok(Some(bytes))
}

#[cfg(not(unix))]
pub(super) fn read_verified_at(
    _root: &PinnedBlobDir,
    _digest: &str,
    _size: u64,
) -> Result<Option<Vec<u8>>> {
    Err(Error::rejected(
        "descriptor-pinned workspace custody is unsupported on this platform",
    ))
}

#[cfg(unix)]
pub(super) fn acquire_workspace_quota_lock(root: &PinnedBlobDir) -> Result<std::fs::File> {
    use std::os::fd::AsFd;
    let name = c".quota.lock";
    let lock =
        match root
            .dir
            .open_file_nofollow(name, libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600)
        {
            Ok(file) => file,
            Err(err) if err.raw_os_error() == Some(libc::EEXIST) => root
                .dir
                .open_file_nofollow(name, libc::O_RDWR, 0)
                .map_err(|e| Error::rejected(format!("workspace quota lock unavailable: {e}")))?,
            Err(err) => {
                return Err(Error::rejected(format!(
                    "workspace quota lock unavailable: {err}"
                )));
            }
        };
    let stat = crate::fd_fs::fstat(lock.as_fd())
        .map_err(|_| Error::rejected("workspace quota lock could not be verified"))?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFREG
        || stat.st_uid != crate::fd_fs::getuid()
        || stat.st_nlink != 1
        || stat.st_mode & 0o777 != 0o600
    {
        return Err(Error::rejected(
            "workspace quota lock has unsafe ownership or mode",
        ));
    }
    crate::fd_fs::flock_exclusive_nonblocking(&lock)
        .map_err(|_| Error::busy("workspace quota admission is busy; retry shortly"))?;
    Ok(lock)
}

#[cfg(not(unix))]
pub(super) fn acquire_workspace_quota_lock(_root: &PinnedBlobDir) -> Result<()> {
    Err(Error::rejected(
        "workspace quota locking is unsupported on this platform",
    ))
}

#[cfg(unix)]
pub(super) struct QuotaFile {
    path: Vec<u8>,
    device: libc::dev_t,
    inode: libc::ino_t,
    pub(super) size: u64,
}

#[cfg(unix)]
pub(super) fn quota_scan_dir(dir: &crate::fd_fs::DirFd) -> Result<Vec<QuotaFile>> {
    use std::os::fd::AsFd;
    let iter = dir
        .read_dir()
        .map_err(|_| Error::rejected("quota accounting could not enumerate a pinned directory"))?;
    let mut files = Vec::new();
    let mut entries = 0u64;
    for entry in iter {
        let name =
            entry.map_err(|_| Error::rejected("quota accounting directory scan was incomplete"))?;
        if matches!(name.as_bytes(), b".quota.lock" | b".gitignore") {
            continue;
        }
        entries = entries
            .checked_add(1)
            .ok_or_else(|| Error::rejected("quota entry count overflow"))?;
        if entries > 1000 {
            return Err(Error::rejected(
                "quota accounting refuses more than 1,000 entries in a residue directory",
            ));
        }
        let child = dir.open_nofollow_fd(&name).map_err(|_| {
            Error::rejected("quota accounting found an unreadable or aliased entry")
        })?;
        let stat = crate::fd_fs::fstat(child.as_fd())
            .map_err(|_| Error::rejected("quota accounting could not inspect an entry"))?;
        if stat.st_mode & libc::S_IFMT != libc::S_IFREG || stat.st_size < 0 {
            return Err(Error::rejected(
                "quota accounting refuses non-regular or ambiguous entries",
            ));
        }
        files.push(QuotaFile {
            path: name.into_bytes(),
            device: stat.st_dev,
            inode: stat.st_ino,
            size: stat.st_size as u64,
        });
    }
    Ok(files)
}

#[cfg(unix)]
pub(super) fn quota_scan_user_tree(root: &PinnedBlobDir) -> Result<Vec<QuotaFile>> {
    use std::os::fd::AsFd;
    fn walk(
        dir: &crate::fd_fs::DirFd,
        prefix: &[u8],
        depth: usize,
        entries: &mut u64,
        files: &mut Vec<QuotaFile>,
    ) -> Result<()> {
        if depth > 8 {
            return Err(Error::rejected(
                "quota accounting found excessive upload-directory depth",
            ));
        }
        let iter = dir.read_dir().map_err(|_| {
            Error::rejected("quota accounting could not enumerate a users directory")
        })?;
        for entry in iter {
            let name =
                entry.map_err(|_| Error::rejected("quota accounting users scan was incomplete"))?;
            if depth == 0 && name.as_bytes() == b".gitignore" {
                continue;
            }
            *entries = entries
                .checked_add(1)
                .ok_or_else(|| Error::rejected("quota entry count overflow"))?;
            if *entries > 10_000 {
                return Err(Error::rejected(
                    "quota accounting refuses an excessive users tree",
                ));
            }
            let child = dir.open_nofollow_fd(&name).map_err(|_| {
                Error::rejected("quota accounting found an unreadable or aliased upload entry")
            })?;
            let stat = crate::fd_fs::fstat(child.as_fd()).map_err(|_| {
                Error::rejected("quota accounting could not inspect an upload entry")
            })?;
            match stat.st_mode & libc::S_IFMT {
                libc::S_IFDIR => {
                    let mut nested = prefix.to_vec();
                    nested.push(b'/');
                    nested.extend_from_slice(name.as_bytes());
                    let nested_dir = crate::fd_fs::DirFd::from_verified_dir(child, &stat)
                        .ok_or_else(|| {
                            Error::rejected("quota accounting could not inspect an upload entry")
                        })?;
                    walk(&nested_dir, &nested, depth + 1, entries, files)?;
                }
                libc::S_IFREG if stat.st_size >= 0 => {
                    let mut path = prefix.to_vec();
                    path.push(b'/');
                    path.extend_from_slice(name.as_bytes());
                    files.push(QuotaFile {
                        path,
                        device: stat.st_dev,
                        inode: stat.st_ino,
                        size: stat.st_size as u64,
                    });
                }
                _ => {
                    return Err(Error::rejected(
                        "quota accounting refuses non-regular or ambiguous upload entries",
                    ));
                }
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(&root.dir, b"users", 0, &mut 0, &mut files)?;
    Ok(files)
}

#[cfg(not(unix))]
pub(super) fn quota_scan_user_tree(_root: &PinnedBlobDir) -> Result<Vec<QuotaFile>> {
    Err(Error::rejected(
        "quota accounting is unsupported on this platform",
    ))
}

/// The stable code a quota refusal carries (the board maps it to 413).
pub const CHAT_QUOTA_CODE: &str = "chat_quota_reached";

pub(super) fn quota_reached(which: &str) -> Error {
    Error::invalid(
        CHAT_QUOTA_CODE,
        format!("chat attachment {which} quota reached"),
    )
}

pub(super) struct QuotaMetadataLedger {
    known_blobs: std::collections::HashSet<(Vec<u8>, u64)>,
    known_user_paths: std::collections::HashSet<(Vec<u8>, u64)>,
    bucket_bytes: u64,
    bucket_objects: u64,
    metadata_objects: u64,
}

pub(super) fn quota_metadata_ledger(store: &Store, scope: &str) -> Result<QuotaMetadataLedger> {
    const INSTANCE_OBJECTS: u64 = 1000;
    let bucket_install = if scope == CHAT_FILE_SCOPE_HOME {
        None
    } else {
        Some(
            ChatFile::parse_scope(scope)?
                .ok_or_else(|| Error::rejected("invalid quota scope"))?
                .0
                .to_owned(),
        )
    };
    let conn = store.conn();
    let mut stmt = conn.prepare(
        "SELECT id,sha256,size,mime,name,scope,context_id,uploader,created,
                user_id,thread_id,location_version FROM chat_files",
    )?;
    let mut rows = stmt.query([])?;
    let mut ledger = QuotaMetadataLedger {
        known_blobs: std::collections::HashSet::new(),
        known_user_paths: std::collections::HashSet::new(),
        bucket_bytes: 0,
        bucket_objects: 0,
        metadata_objects: 0,
    };
    while let Some(row) = rows.next()? {
        let file = row_chat_file(row)?;
        if file.size > CHAT_FILE_MAX_BYTES || !valid_digest(&file.sha256) {
            return Err(Error::rejected(
                "quota accounting found invalid original metadata",
            ));
        }
        let parsed_scope = ChatFile::parse_scope(&file.scope)?;
        let same_bucket = match (bucket_install.as_deref(), parsed_scope) {
            (None, None) => true,
            (Some(wanted), Some((install, _))) => install == wanted,
            _ => false,
        };
        ledger.metadata_objects = ledger
            .metadata_objects
            .checked_add(1)
            .ok_or_else(|| Error::rejected("quota object count overflow"))?;
        if ledger.metadata_objects > INSTANCE_OBJECTS {
            return Err(quota_reached("instance"));
        }
        match (
            file.location_version,
            file.user_id.as_deref(),
            file.thread_id.as_deref(),
        ) {
            (None, None, None) => {
                ledger
                    .known_blobs
                    .insert((file.sha256.as_bytes().to_vec(), file.size));
            }
            (Some(1), Some(user), Some(thread))
                if valid_upload_account_id(user)
                    && valid_native_thread_id(thread)
                    && valid_id(&file.id)
                    && sanitize_name(&file.name).ok().as_deref() == Some(file.name.as_str()) =>
            {
                let path = format!(
                    "users/{user}/threads/{thread}/uploads/{}/{}",
                    file.id, file.name
                );
                ledger
                    .known_user_paths
                    .insert((path.into_bytes(), file.size));
            }
            _ => {
                return Err(Error::rejected(
                    "quota accounting found malformed versioned ownership metadata",
                ));
            }
        }
        if same_bucket {
            ledger.bucket_bytes = ledger
                .bucket_bytes
                .checked_add(file.size)
                .ok_or_else(|| Error::rejected("quota byte count overflow"))?;
            ledger.bucket_objects = ledger
                .bucket_objects
                .checked_add(1)
                .ok_or_else(|| Error::rejected("quota object count overflow"))?;
        }
    }
    Ok(ledger)
}

pub(super) fn enforce_workspace_quota(
    store: &Store,
    root: &PinnedBlobDir,
    workspace_dir: &Path,
    scope: &str,
    new_size: u64,
) -> Result<()> {
    const INSTANCE_BYTES: u64 = 1024 * 1024 * 1024;
    const INSTANCE_OBJECTS: u64 = 1000;
    const BUCKET_BYTES: u64 = 256 * 1024 * 1024;
    const BUCKET_OBJECTS: u64 = 250;
    #[cfg(unix)]
    {
        let mut observed = quota_scan_dir(&root.dir)?;
        if let Some(users) = workspace_users_dir(workspace_dir, false)? {
            observed.extend(quota_scan_user_tree(&users)?);
        }
        let ledger = quota_metadata_ledger(store, scope)?;
        let known_blobs = ledger.known_blobs;
        let known_user_paths = ledger.known_user_paths;
        let bucket_bytes = ledger.bucket_bytes;
        let bucket_metadata = ledger.bucket_objects;
        let metadata_objects = ledger.metadata_objects;
        let mut physical =
            std::collections::HashMap::<(libc::dev_t, libc::ino_t), (u64, bool)>::new();
        for file in observed {
            let known = if file.path.starts_with(b"users/") {
                known_user_paths.contains(&(file.path, file.size))
            } else {
                known_blobs.contains(&(file.path, file.size))
            };
            let entry = physical
                .entry((file.device, file.inode))
                .or_insert((file.size, false));
            if entry.0 != file.size {
                return Err(Error::rejected(
                    "quota accounting observed inconsistent inode sizes",
                ));
            }
            entry.1 |= !known;
        }
        let mut physical_bytes = 0u64;
        let mut unknown_bytes = 0u64;
        let mut unknown_objects = 0u64;
        for (size, unknown) in physical.values().copied() {
            physical_bytes = physical_bytes
                .checked_add(size)
                .ok_or_else(|| Error::rejected("quota byte count overflow"))?;
            if unknown {
                unknown_bytes = unknown_bytes
                    .checked_add(size)
                    .ok_or_else(|| Error::rejected("quota byte count overflow"))?;
                unknown_objects = unknown_objects
                    .checked_add(1)
                    .ok_or_else(|| Error::rejected("quota object count overflow"))?;
            }
        }
        let physical_files = u64::try_from(physical.len())
            .map_err(|_| Error::rejected("quota object count overflow"))?;
        let projected_instance = physical_bytes
            .checked_add(new_size)
            .ok_or_else(|| Error::rejected("quota byte count overflow"))?;
        // Reserve one prospective physical custody file and one metadata row.
        // An exact scoped replay returns before this admission check.
        let projected_objects = physical_files
            .checked_add(metadata_objects)
            .and_then(|n| n.checked_add(2))
            .ok_or_else(|| Error::rejected("quota object count overflow"))?;
        let projected_bucket_bytes = bucket_bytes
            .checked_add(unknown_bytes)
            .and_then(|n| n.checked_add(new_size))
            .ok_or_else(|| Error::rejected("quota byte count overflow"))?;
        let projected_bucket_objects = bucket_metadata
            .checked_add(unknown_objects)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| Error::rejected("quota object count overflow"))?;
        if projected_instance > INSTANCE_BYTES || projected_objects > INSTANCE_OBJECTS {
            return Err(quota_reached("instance"));
        }
        if projected_bucket_bytes > BUCKET_BYTES || projected_bucket_objects > BUCKET_OBJECTS {
            return Err(quota_reached("scope"));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (
            store,
            root,
            scope,
            new_size,
            INSTANCE_BYTES,
            INSTANCE_OBJECTS,
            BUCKET_BYTES,
            BUCKET_OBJECTS,
        );
        Err(Error::rejected(
            "workspace quota accounting is unsupported on this platform",
        ))
    }
}

/// Read an already-opened descriptor with a hard cap. The descriptor is
/// verified to be a regular file and its length checked BEFORE any
/// read, so a declared row can never cause an arbitrarily large read,
/// and the bytes returned are exactly the bytes whose length was
/// checked. The caller already confined the open (no-follow,
/// non-blocking); nothing is re-opened by path.
pub(super) fn read_bounded_file(f: &std::fs::File, cap: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(Error::rejected(
            "not a regular file — refusing symlinks, FIFOs and devices",
        ));
    }
    if meta.len() > cap {
        return Err(Error::rejected(format!(
            "the bytes grew past the {cap}-byte cap on disk"
        )));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err(Error::rejected(
            "the bytes changed while they were being read",
        ));
    }
    Ok(bytes)
}

/// Open the caller-supplied upload source confined to the server-owned
/// staging directory. The caller's path is used only to name a leaf and
/// to prove (by canonicalized parent) that it claims
/// `<state>/wiki-uploads`; the read itself opens that server-owned
/// directory by its lexical path once (no-follow directory descriptor —
/// a symlinked staging dir refuses) and opens the leaf relative to it
/// with `O_NOFOLLOW|O_NONBLOCK`, so a caller-controlled ancestor alias
/// substituted after the check cannot redirect the read and a
/// symlink/FIFO/device leaf is refused without blocking.
/// `Ok(None)` when the leaf does not exist.
pub(super) fn open_upload_source(state_dir: &Path, tmp: &Path) -> Result<Option<std::fs::File>> {
    let uploads = state_dir.join(crate::wiki::UPLOAD_DIR);
    let uploads_canon = uploads.canonicalize().unwrap_or_else(|_| uploads.clone());
    let parent = tmp.parent().ok_or_else(|| {
        Error::rejected(format!(
            "chat_file_upload refused: tmp {} has no parent directory",
            tmp.display()
        ))
    })?;
    let parent_canon = parent
        .canonicalize()
        .map_err(|e| Error::rejected(format!("chat_file_upload tmp {}: {e}", tmp.display())))?;
    if parent_canon != uploads_canon {
        return Err(Error::rejected(format!(
            "chat_file_upload refused: tmp must be a file directly under {}",
            uploads.display()
        )));
    }
    let name = tmp.file_name().ok_or_else(|| {
        Error::rejected(format!(
            "chat_file_upload refused: tmp {} has no file name",
            tmp.display()
        ))
    })?;
    if name.is_empty() || name == "." || name == ".." {
        return Err(Error::rejected(format!(
            "chat_file_upload refused: tmp {} is not a normal leaf name",
            tmp.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let dirfd = match crate::fd_fs::DirFd::open_nofollow(&uploads) {
            Ok(dir) => dir,
            Err(e) => {
                // `O_DIRECTORY|O_NOFOLLOW` on a symlink is `ENOTDIR` on
                // Linux, not `ELOOP`: name the refusal from lstat.
                if e.raw_os_error() == Some(libc::ELOOP)
                    || std::fs::symlink_metadata(&uploads)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false)
                {
                    return Err(Error::rejected(format!(
                        "chat_file_upload refused: the staging dir {} is a symlink — refusing to follow it",
                        uploads.display()
                    )));
                }
                return Err(Error::rejected(format!(
                    "chat_file_upload refused: cannot open the staging dir {}: {e}",
                    uploads.display()
                )));
            }
        };
        let leaf = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| Error::rejected("chat_file_upload refused: tmp name is not usable"))?;
        match dirfd.open_readonly_nofollow(&leaf) {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(None),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => Err(Error::rejected(
                "chat_file_upload refused: tmp is a symlink — refusing to follow it",
            )),
            Err(e) => Err(Error::rejected(format!(
                "chat_file_upload tmp {}: {e}",
                tmp.display()
            ))),
        }
    }
    #[cfg(not(unix))]
    {
        match std::fs::File::open(uploads_canon.join(name)) {
            Ok(f) => Ok(Some(f)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::rejected(format!(
                "chat_file_upload tmp {}: {e}",
                tmp.display()
            ))),
        }
    }
}

/// An anonymous (`O_TMPFILE`) custody inode in the pinned directory.
/// Publication links this very inode, so the published bytes are the
/// checked bytes and no named stage can be raced or left behind.
#[cfg(target_os = "linux")]
pub(super) struct PinnedStage {
    root_dir: crate::fd_fs::DirFd,
    pub(super) file: std::fs::File,
}

#[cfg(target_os = "linux")]
impl PinnedStage {
    pub(super) fn read_back(&self, cap: u64) -> Result<Vec<u8>> {
        use std::io::Seek;
        let mut file = self.file.try_clone()?;
        file.seek(std::io::SeekFrom::Start(0))?;
        read_bounded_file(&file, cap)
    }
}

#[cfg(target_os = "linux")]
pub(super) fn write_stage_at(root: &PinnedBlobDir, bytes: &[u8]) -> Result<PinnedStage> {
    use std::io::Write;
    let file = root.dir.open_tmpfile(0o600).map_err(|err| {
        Error::rejected(format!(
            "workspace filesystem does not support anonymous O_TMPFILE custody; refusing named-stage fallback: {err}"
        ))
    })?;
    if !file.metadata()?.is_file() {
        return Err(Error::rejected(
            "anonymous workspace stage is not a regular file",
        ));
    }
    let root_dir = root
        .dir
        .try_clone()
        .map_err(|_| Error::rejected("cannot retain workspace custody descriptor"))?;
    let stage = PinnedStage { root_dir, file };
    let mut writer = stage.file.try_clone()?;
    writer.write_all(bytes)?;
    writer.sync_all()?;
    let mut check = stage.file.try_clone()?;
    use std::io::Seek;
    check.seek(std::io::SeekFrom::Start(0))?;
    let reread = read_bounded_file(&check, CHAT_FILE_MAX_BYTES)?;
    if reread != bytes {
        return Err(Error::rejected(
            "workspace custody stage changed before publication",
        ));
    }
    Ok(stage)
}

/// Anonymous `O_TMPFILE` custody is Linux-only; elsewhere an upload
/// fails closed rather than falling back to a named, racy stage.
#[cfg(not(target_os = "linux"))]
pub(super) enum PinnedStage {}

#[cfg(not(target_os = "linux"))]
impl PinnedStage {
    pub(super) fn read_back(&self, _cap: u64) -> Result<Vec<u8>> {
        match *self {}
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn write_stage_at(_root: &PinnedBlobDir, _bytes: &[u8]) -> Result<PinnedStage> {
    Err(Error::rejected(
        "chat attachments are not supported on this platform",
    ))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn publish_blob_at(stage: &PinnedStage, _digest: &str, _size: u64) -> Result<()> {
    match *stage {}
}

#[cfg(target_os = "linux")]
pub(super) fn publish_blob_at(stage: &PinnedStage, digest: &str, size: u64) -> Result<()> {
    let dest =
        std::ffi::CString::new(digest).map_err(|_| Error::rejected("invalid retained digest"))?;
    match stage.root_dir.link_fd(&stage.file, &dest) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let root_copy = stage
                .root_dir
                .try_clone()
                .map_err(|_| Error::rejected("cannot retain workspace custody descriptor"))?;
            if matches!(
                read_verified_at(&PinnedBlobDir { dir: root_copy }, digest, size),
                Ok(Some(_))
            ) {
                return Ok(());
            }
            Err(Error::rejected(
                "existing workspace blob failed digest verification; refusing overwrite",
            ))
        }
        Err(error) => Err(Error::rejected(format!(
            "could not publish workspace blob from its owned inode: {error}"
        ))),
    }
}
