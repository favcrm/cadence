//! Release path parsing shared with [`crate::master::confine`] and `cadence-ops::upgrade`.

use std::path::{Path, PathBuf};

pub const BINARY: &str = "cadence";

/// A full lowercase 40-hex commit id — never an abbreviation, a ref
/// name, or anything a shell or `gh` could read as an option.
pub fn is_full_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `<dir>/<40-hex>/cadence` → `(<dir>, sha)`.
#[doc(hidden)]
pub fn release_of(target: &Path) -> Option<(PathBuf, String)> {
    if target.file_name()? != BINARY {
        return None;
    }
    let sha_dir = target.parent()?;
    let sha = sha_dir.file_name()?.to_str()?;
    if !is_full_sha(sha) {
        return None;
    }
    Some((sha_dir.parent()?.to_path_buf(), sha.to_string()))
}

/// A release tag as `install.sh` names its directory: `v` and a version
/// made of ASCII alphanumerics and `.+_-`, starting with a digit.
pub fn is_version_tag(s: &str) -> bool {
    s.strip_prefix('v').is_some_and(|v| {
        v.starts_with(|c: char| c.is_ascii_digit())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
    })
}

/// The releases dir holding a link target: `<dir>/<40-hex>/cadence` (an
/// upgrade) or `<dir>/v<version>/cadence` (an `install.sh` release).
#[doc(hidden)]
pub fn releases_dir_of(target: &Path) -> Option<PathBuf> {
    if let Some((dir, _)) = release_of(target) {
        return Some(dir);
    }
    if target.file_name()? != BINARY {
        return None;
    }
    let tag_dir = target.parent()?;
    if !is_version_tag(tag_dir.file_name()?.to_str()?) {
        return None;
    }
    Some(tag_dir.parent()?.to_path_buf())
}
