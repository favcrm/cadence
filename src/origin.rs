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

/// The checkout's trimmed `origin` URL. `None` only when git itself
/// refuses; a configured-but-blank URL is `Some("")`, because callers
/// already distinguish "no origin" from "empty origin".
pub fn url(root: &Path) -> Option<String> {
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
    let (out, _) = crate::proc::run_bounded_limited(&mut cmd, TIMEOUT, OUTPUT_LIMIT).ok()?;
    if !out.status.success() {
        return None;
    }
    // The buffer is capped at OUTPUT_LIMIT. An over-limit result is still a
    // *configured* origin, so callers take their "present but unsupported"
    // branch instead of the missing-origin one.
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `owner/name` when the checkout's origin is a supported GitHub remote.
pub fn slug(root: &Path) -> Option<String> {
    cadence_core::github::origin_slug(&url(root)?).map(str::to_owned)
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
        assert_eq!(url(root), None);
        git(root, &["config", "remote.origin.url", ""]);
        assert_eq!(url(root), Some(String::new()));
        assert_eq!(slug(root), None);
    }
}
