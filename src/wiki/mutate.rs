use super::*;

/// `wiki write` — a text page. `if_rev` is the optimistic-concurrency
/// token: `ABSENT` ("none") requires a missing page, a `fnv1a:` rev
/// must equal the current content's. Returns `{rev}` on success, or
/// `{conflict: "if_rev", current_rev}` on a stale token — never a
/// lost update.
pub fn write(
    pm: &Pm,
    caller: &Caller,
    path: &str,
    text: &str,
    if_rev: Option<&str>,
) -> Result<Value> {
    let norm = normalize(path)?;
    if norm.is_empty() {
        return Err(Error::rejected(
            "wiki write '' refused: the root is a directory",
        ));
    }
    let segs: Vec<&str> = norm.split('/').collect();
    allowed(pm, caller, Op::Write, &segs)?;
    if let View::Real = classify(&segs) {
    } else {
        unreachable!("allowed() refused the views before here")
    }
    if text.len() as u64 > TEXT_CAP {
        return Err(Error::rejected(format!(
            "wiki write '{norm}' refused: text over the {TEXT_CAP}-byte cap"
        )));
    }
    let warnings = crate::secret::guard(&format!("wiki/{norm}"), text)?;
    let vault = vault_dir(pm)?;
    let abs = resolve(&vault, &norm)?;
    let _lock = pm.lock()?;
    let gitignore = ensure_layout(pm)?;

    match logical_kind(&vault, &norm)? {
        Kind::Dir => {
            return Err(Error::rejected(format!(
                "wiki write '{norm}' refused: a directory exists there"
            )))
        }
        Kind::Blob => {
            return Err(Error::rejected(format!(
                "wiki write '{norm}' refused: a blob page exists there — rm it first"
            )))
        }
        Kind::None | Kind::Text => {}
    }
    let cur = rev_of(&abs)?;
    if let Some(want) = if_rev {
        if want != cur {
            return Ok(json!({"conflict": "if_rev", "current_rev": cur, "path": norm}));
        }
    }
    if let Some(parent) = abs.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let before = std::fs::read(&abs).ok();
    let tmp = abs.with_extension("wiki.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &abs)?;

    let mut paths = vec![abs.clone()];
    if let Some(g) = gitignore {
        paths.push(g);
    }
    let subject = format!("wiki: write {norm}");
    let actor = caller.actor();
    let committed = crate::issue::write::commit_who(pm, &paths, &subject, &[], &actor, None);
    if let Err(e) = committed {
        restore(&abs, before);
        return Err(e);
    }
    let mut out = json!({
        "path": norm,
        "rev": rev_of(&abs)?,
        "committed": true,
        "foreign_files": committed.unwrap_or_default(),
    });
    if !warnings.is_empty() {
        out["secret_warnings"] = crate::secret::warnings_json(&warnings);
    }
    Ok(out)
}

/// Put `before` back at `abs` (or remove what this write created) —
/// a refused commit leaves neither an index entry nor a half-write.
pub(super) fn restore(abs: &Path, before: Option<Vec<u8>>) {
    match before {
        Some(bytes) => {
            let _ = std::fs::write(abs, bytes);
        }
        None => {
            let _ = std::fs::remove_file(abs);
        }
    }
}

/// `wiki mkdir` — creates the dir plus a `.gitkeep` (invisible to
/// `ls`; git cannot track an empty dir) and commits it.
pub fn mkdir(pm: &Pm, caller: &Caller, path: &str) -> Result<Value> {
    let norm = normalize(path)?;
    if norm.is_empty() {
        return Err(Error::rejected("wiki mkdir '' refused: the root exists"));
    }
    let segs: Vec<&str> = norm.split('/').collect();
    allowed(pm, caller, Op::Write, &segs)?;
    if classify(&segs) != View::Real {
        unreachable!()
    }
    let vault = vault_dir(pm)?;
    let abs = resolve(&vault, &norm)?;
    let _lock = pm.lock()?;
    let gitignore = ensure_layout(pm)?;
    match logical_kind(&vault, &norm)? {
        Kind::Dir => return Ok(json!({"path": norm, "created": false})),
        Kind::Text | Kind::Blob => {
            return Err(Error::rejected(format!(
                "wiki mkdir '{norm}' refused: a file exists there"
            )))
        }
        Kind::None => {}
    }
    // Directories this call creates, deepest first, for rollback.
    let mut made: Vec<PathBuf> = Vec::new();
    for a in abs.ancestors() {
        if a.symlink_metadata().is_ok() {
            break;
        }
        made.push(a.to_path_buf());
    }
    let keep = abs.join(".gitkeep");
    let created = std::fs::create_dir_all(&abs)
        .and_then(|()| std::fs::write(&keep, ""))
        .map_err(Error::from)
        .and_then(|()| {
            let mut paths = vec![keep.clone()];
            if let Some(g) = gitignore {
                paths.push(g);
            }
            let actor = caller.actor();
            crate::issue::write::commit_who(
                pm,
                &paths,
                &format!("wiki: mkdir {norm}"),
                &[],
                &actor,
                None,
            )
        });
    if let Err(e) = created {
        // Remove only what this call made; `remove_dir` leaves a
        // non-empty directory alone.
        let _ = std::fs::remove_file(&keep);
        for d in &made {
            let _ = std::fs::remove_dir(d);
        }
        return Err(e);
    }
    Ok(json!({"path": norm, "created": true}))
}

/// `rm`'s landing-directory grammar — `<millis>-<8 lowercase hex>`, the
/// exact shape [`rm`] mints (and `trash`'s own selector parser accepts).
/// `mv` validates the key on its own, never as the first segment of the
/// logical path: the synthetic landing id must not spend the original
/// path's [`DEPTH_CAP`]/[`PATH_CAP`] budget.
pub(super) const LANDING_STAMP_MAX: usize = 20;
pub(super) const LANDING_NONCE: usize = 8;

pub(super) fn valid_landing_key(key: &str) -> bool {
    let Some((stamp, nonce)) = key.split_once('-') else {
        return false;
    };
    !stamp.is_empty()
        && stamp.len() <= LANDING_STAMP_MAX
        && stamp.bytes().all(|b| b.is_ascii_digit())
        && nonce.len() == LANDING_NONCE
        && nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `wiki mv` — rename a page, dir or blob page. Both endpoints pass
/// the write ACL; the destination must not exist. A `from` under
/// `.trash/` restores — operator only (trash is operator-managed).
pub fn mv(pm: &Pm, caller: &Caller, from: &str, to: &str) -> Result<Value> {
    // The source is read as it moves, and the destination may be a place the
    // project gate does not cover (`global/`). Gating the source is what stops
    // a move from laundering a private page out of its project.
    if !admitted(pm, caller, from) {
        return Err(no_such_page(from));
    }
    let norm_to = normalize(to)?;
    if norm_to.is_empty() {
        return Err(Error::rejected("wiki mv refused: destination is the root"));
    }
    let segs_to: Vec<&str> = norm_to.split('/').collect();
    let vault = vault_dir(pm)?;

    // A `.trash/<key>/<orig>` source is a restore: operator only.
    // A trashed blob page keeps its `<orig>.blob` pointer name — the
    // logical name is what normalizes (the pointer suffix is the
    // store's own, never API-addressable elsewhere).
    let (src_abs, from_label, src_is_pointer) = match from.strip_prefix(".trash/") {
        Some(rel) => {
            if !matches!(caller, Caller::Operator) {
                return Err(Error::rejected(
                    "wiki mv refused: restoring from .trash/ is the operator's",
                ));
            }
            // The landing id is validated on its own; the optional tail is
            // the original logical path. Without a tail the legacy
            // whole-landing form (`cadence wiki mv .trash/<key> <to>`)
            // restores the landing root itself.
            let (key, orig) = match rel.split_once('/') {
                Some((key, orig)) => (key, Some(orig)),
                None => (rel, None),
            };
            if !valid_landing_key(key) {
                return Err(Error::rejected(format!(
                    "wiki mv refused: '{key}' is not a trash landing id"
                )));
            }
            // Only the ORIGINAL path is a logical path, so it keeps the
            // full 32-segment / 2048-byte budget it had before `rm`.
            let (src_rel, is_pointer) = match orig {
                Some(orig) => {
                    let (norm_orig, is_pointer) = match orig.strip_suffix(".blob") {
                        Some(base) => (normalize(base)?, true),
                        None => (normalize(orig)?, false),
                    };
                    if norm_orig.is_empty() {
                        return Err(Error::rejected("wiki mv refused: empty trash path"));
                    }
                    if is_pointer {
                        (format!("{norm_orig}.blob"), true)
                    } else {
                        (norm_orig, false)
                    }
                }
                None => (String::new(), false),
            };
            let label = if src_rel.is_empty() {
                format!(".trash/{key}")
            } else {
                format!(".trash/{key}/{src_rel}")
            };
            // CAD-2018: resolve the landing component by component with
            // symlinks refused — a planted `.trash/<key>/x -> /etc` must
            // never turn an ancestor into a source outside the vault. The
            // same walk runs again under the write lock in `mv_real`.
            (resolve(&vault, &label)?, label, is_pointer)
        }
        None => {
            let norm_from = normalize(from)?;
            if norm_from.is_empty() {
                return Err(Error::rejected("wiki mv refused: source is the root"));
            }
            let segs_from: Vec<&str> = norm_from.split('/').collect();
            allowed(pm, caller, Op::Remove, &segs_from)?;
            if classify(&segs_from) != View::Real {
                unreachable!()
            }
            (resolve(&vault, &norm_from)?, norm_from, false)
        }
    };
    allowed(pm, caller, Op::Write, &segs_to)?;
    if classify(&segs_to) != View::Real {
        unreachable!()
    }
    // A pointer restore lands the pointer at `<to>.blob`; every other
    // move lands its source at `<to>`. Both spellings of the
    // destination must be free (mv_real re-checks under the lock).
    let dst_abs = if src_is_pointer {
        if resolve(&vault, &norm_to)?.symlink_metadata().is_ok() {
            return Err(Error::rejected(format!(
                "wiki mv '{from_label}' → '{norm_to}' refused: destination exists"
            )));
        }
        vault.join(format!("{norm_to}.blob"))
    } else {
        resolve(&vault, &norm_to)?
    };

    // Never move a dir into itself or its own descendant.
    if dst_abs.starts_with(&src_abs) {
        return Err(Error::rejected(format!(
            "wiki mv '{from_label}' → '{norm_to}' refused: cannot move a directory \
             into itself"
        )));
    }
    match src_abs.symlink_metadata() {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // A blob page moves its pointer file — on a restore the
            // pointer is what `.trash/<stamp>/<orig>.blob` holds.
            let pointer = vault.join(format!("{from_label}.blob"));
            if pointer.is_file() {
                return mv_real(
                    pm,
                    caller,
                    &pointer,
                    &vault.join(format!("{norm_to}.blob")),
                    &from_label,
                    &norm_to,
                );
            }
            return Err(Error::rejected(format!(
                "wiki mv '{from_label}': no such page"
            )));
        }
        Err(e) => return Err(e.into()),
    }
    mv_real(pm, caller, &src_abs, &dst_abs, &from_label, &norm_to)
}

pub(super) fn mv_real(
    pm: &Pm,
    caller: &Caller,
    src: &Path,
    dst: &Path,
    from_label: &str,
    to: &str,
) -> Result<Value> {
    // CAD-912 test seam (cfg(test) only): runs once between the
    // pre-lock look and the writer lock, to publish a destination there.
    #[cfg(test)]
    before_mv_lock::run();
    let _lock = pm.lock()?;
    // Check the logical destination, not `dst`: a blob page moves to
    // `<to>.blob`, and a text page or dir at `<to>` must refuse too.
    let vault = vault_dir(pm)?;
    if logical_kind(&vault, to)? != Kind::None {
        return Err(Error::rejected(format!(
            "wiki mv '{from_label}' → '{to}' refused: destination exists"
        )));
    }
    if from_label.starts_with(".trash/") {
        // CAD-2018: a restore is proved under THIS lock, so no wiki
        // writer can swap the landing between the proof and the move.
        // Every component from the vault down is a real entry (a
        // symlinked ancestor could otherwise move a file outside the
        // vault), and the landing itself holds no symlink, no
        // non-logical name, and only blob pointers whose stored bytes
        // are present at the recorded size. It does not claim custody
        // against a privileged process changing the tree afterwards.
        //
        // The destination `to` is part of the proof: a directory's
        // descendants inherit its depth and byte budget, so restoring to
        // a root already at DEPTH_CAP or PATH_CAP would land children
        // that `normalize` refuses — pages no read could ever address.
        // A refusal here leaves the landing untouched.
        let rel = src
            .strip_prefix(&vault)
            .ok()
            .and_then(Path::to_str)
            .ok_or_else(|| {
                Error::internal(format!(
                    "wiki mv restore source {} is outside the vault",
                    src.display()
                ))
            })?;
        if resolve(&vault, rel)?.as_path() != src {
            return Err(Error::internal(format!(
                "wiki mv restore source {} did not resolve to itself",
                src.display()
            )));
        }
        trash::check_restore_destination(&vault, src, to)?;
    }
    let gitignore = ensure_layout(pm)?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(src, dst)?;
    let mut paths = vec![src.to_path_buf(), dst.to_path_buf()];
    if let Some(g) = gitignore {
        paths.push(g);
    }
    let actor = caller.actor();
    if let Err(e) = crate::issue::write::commit_who(
        pm,
        &paths,
        &format!("wiki: mv {from_label} → {to}"),
        &[],
        &actor,
        None,
    ) {
        let _ = std::fs::rename(dst, src);
        return Err(e);
    }
    Ok(json!({"from": from_label, "to": to, "moved": true}))
}

/// `wiki rm` — move a page, dir or blob page to
/// `.trash/<stamp>-<nonce>/<orig>`, returning the restore path a
/// `wiki mv` from it takes. The blob bytes stay in `.blobs/`
/// (content-addressed; unreferenced blobs are GC work, not this op).
pub fn rm(pm: &Pm, caller: &Caller, path: &str) -> Result<Value> {
    let norm = normalize(path)?;
    if norm.is_empty() {
        return Err(Error::rejected("wiki rm '' refused: the root stays"));
    }
    let segs: Vec<&str> = norm.split('/').collect();
    allowed(pm, caller, Op::Remove, &segs)?;
    if classify(&segs) != View::Real {
        unreachable!()
    }
    let vault = vault_dir(pm)?;
    let abs = resolve(&vault, &norm)?;
    // What moves: the page itself, or its blob pointer file.
    let src = match abs.symlink_metadata() {
        Ok(_) => abs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let pointer = vault.join(format!("{norm}.blob"));
            match pointer.symlink_metadata() {
                Ok(m) if m.is_file() && !m.file_type().is_symlink() => pointer,
                _ => return Err(Error::rejected(format!("wiki rm '{norm}': no such page"))),
            }
        }
        Err(e) => return Err(e.into()),
    };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let nonce = &uuid::Uuid::new_v4().simple().to_string()[..8];
    let rel = src.strip_prefix(&vault).unwrap_or(&src);
    let dst = trash_dir(&vault).join(format!("{stamp}-{nonce}")).join(rel);
    let restore = format!(".trash/{stamp}-{nonce}/{}", rel.display());
    let _lock = pm.lock()?;
    let gitignore = ensure_layout(pm)?;
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&src, &dst)?;
    let mut paths = vec![src.clone(), dst.clone()];
    if let Some(g) = gitignore {
        paths.push(g);
    }
    let actor = caller.actor();
    if let Err(e) = crate::issue::write::commit_who(
        pm,
        &paths,
        &format!("wiki: rm {norm} → {restore}"),
        &[],
        &actor,
        None,
    ) {
        let _ = std::fs::rename(&dst, &src);
        return Err(e);
    }
    Ok(json!({"path": norm, "trash": restore, "removed": true}))
}
