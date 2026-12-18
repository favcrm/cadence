//! Native bounded-process adapter for the workspace's Git origin interface.

use std::path::Path;

pub use cadence_git::origin::OriginUrl;

/// Read the checkout's `origin` using the same process supervision as
/// other native operations.
pub fn read(root: &Path) -> OriginUrl {
    cadence_git::origin::read_with(root, |cmd, timeout, limit| {
        crate::proc::run_bounded_limited(cmd, timeout, limit)
            .ok()
            .map(|(out, bounds)| (out, bounds.stdout_exceeded))
    })
}

/// A trimmed origin, or an empty string for a present but unusable value.
pub fn url(root: &Path) -> Option<String> {
    read(root).into_url()
}

/// `owner/name` when the checkout's origin is a supported GitHub remote.
pub fn slug(root: &Path) -> Option<String> {
    read(root).into_slug()
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_remove("GIT_DIR")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A configured-but-blank URL is a successful read, not a missing
    /// remote: reconcile and the verdict bridge branch on that difference.
    #[test]
    fn a_missing_origin_is_none_and_a_blank_one_is_some_empty() {
        let checkout = tempfile::tempdir().unwrap();
        let root = checkout.path();
        git(root, &["init", "--quiet"]);
        assert!(matches!(read(root), OriginUrl::Missing));
        assert_eq!(url(root), None);
        git(root, &["config", "remote.origin.url", ""]);
        assert!(matches!(read(root), OriginUrl::Blank));
        assert_eq!(url(root), Some(String::new()));
        assert_eq!(slug(root), None);
    }

    #[test]
    fn new_git_blank_url_fallback_is_distinguished_from_a_literal_origin() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{ExitStatus, Output};

        for (configured, blank) in [
            (&b"\0"[..], true),
            (&b"old\0\0"[..], true),
            (&b"origin\0"[..], false),
            (&b"origin\n\0"[..], false),
        ] {
            let mut calls = 0;
            let result = cadence_git::origin::read_with(Path::new("."), |_, _, _| {
                calls += 1;
                Some((
                    Output {
                        status: ExitStatus::from_raw(0),
                        stdout: if calls == 1 {
                            b"origin\n".to_vec()
                        } else {
                            configured.to_vec()
                        },
                        stderr: Vec::new(),
                    },
                    false,
                ))
            });
            assert_eq!(calls, 2);
            if blank {
                assert!(matches!(result, OriginUrl::Blank));
            } else {
                assert!(matches!(result, OriginUrl::Complete(value) if value == "origin"));
            }
        }
    }

    /// An over-limit value is present but unusable: callers must not fall
    /// into the missing-origin branch, and no truncated prefix may reach a
    /// URL parser that could name a different repository.
    #[test]
    fn an_over_limit_origin_is_present_but_not_a_url() {
        let checkout = tempfile::tempdir().unwrap();
        let root = checkout.path();
        git(root, &["init", "--quiet"]);
        let huge = "h".repeat(70 * 1024);
        git(root, &["config", "remote.origin.url", &huge]);
        assert!(matches!(read(root), OriginUrl::OverLimit));
        assert_eq!(url(root), Some(String::new()));
        assert_eq!(slug(root), None);
    }
}
