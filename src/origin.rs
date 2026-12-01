//! Checkout `origin` resolution: one git read, one GitHub parser.
//!
//! Callers keep their own policy — whether a missing origin is an error,
//! what they report, and which remote forms they accept — but they no
//! longer spawn `git remote get-url` themselves.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// A local `git remote get-url` cannot take this long; a hung read must
/// not stall a finish, a sync or a status post.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A remote URL larger than this is not one we can honour; the read is
/// bounded so a hostile config cannot stream forever.
const OUTPUT_LIMIT: usize = 64 * 1024;

/// One read of the checkout's `origin`.
pub enum OriginUrl {
    /// A complete, readable URL.
    Complete(String),
    /// Configured, but the value is blank.
    Blank,
    /// Configured, but too large to represent safely. The bytes are
    /// discarded: a truncated prefix could name another repository.
    OverLimit,
    /// Not configured, or git refused the read.
    Missing,
}

/// The checkout's `origin`, read once. Callers that only need "present
/// versus missing" use [`url`]; callers that key on repository identity
/// match the variants directly.
pub fn read(root: &Path) -> OriginUrl {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args(["remote", "get-url", "origin"])
        // The strictest caller reads this under the tracker lock: never
        // lazily fetch, never use the network, never prompt.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    let Ok((out, bounds)) = crate::proc::run_bounded_limited(&mut cmd, TIMEOUT, OUTPUT_LIMIT)
    else {
        return OriginUrl::Missing;
    };
    if !out.status.success() {
        return OriginUrl::Missing;
    }
    if bounds.stdout_exceeded {
        return OriginUrl::OverLimit;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if value.is_empty() {
        OriginUrl::Blank
    } else {
        OriginUrl::Complete(value)
    }
}

/// The checkout's trimmed `origin` URL. `None` only when git refuses; a
/// configured-but-blank or over-limit value is `Some("")`, because callers
/// already treat "present but unusable" differently from "no origin".
pub fn url(root: &Path) -> Option<String> {
    match read(root) {
        OriginUrl::Complete(url) => Some(url),
        OriginUrl::Blank | OriginUrl::OverLimit => Some(String::new()),
        OriginUrl::Missing => None,
    }
}

/// `owner/name` when the checkout's origin is a supported GitHub remote.
pub fn slug(root: &Path) -> Option<String> {
    match read(root) {
        OriginUrl::Complete(url) => cadence_core::github::origin_slug(&url).map(str::to_owned),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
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
