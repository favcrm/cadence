//! Bounded local reads of the checkout's `origin`.

use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use crate::github::origin_slug;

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

impl OriginUrl {
    /// A trimmed URL, or an empty string for a present but unusable origin.
    /// `None` is reserved for a missing origin or a refused read.
    pub fn into_url(self) -> Option<String> {
        match self {
            Self::Complete(url) => Some(url),
            Self::Blank | Self::OverLimit => Some(String::new()),
            Self::Missing => None,
        }
    }

    /// `owner/name` only from a complete, supported GitHub remote.
    pub fn into_slug(self) -> Option<String> {
        match self {
            Self::Complete(url) => origin_slug(&url).map(str::to_owned),
            _ => None,
        }
    }
}

/// Build the local origin command and run it through the caller's
/// bounded process runner. The runner returns its captured output with
/// a boolean recording whether stdout exceeded the limit; `None` is a
/// failed execution. An over-limit prefix is never parsed as a URL.
pub fn read_with(
    root: &Path,
    mut run: impl FnMut(&mut Command, Duration, usize) -> Option<(Output, bool)>,
) -> OriginUrl {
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
    let Some((out, stdout_exceeded)) = run(&mut cmd, TIMEOUT, OUTPUT_LIMIT) else {
        return OriginUrl::Missing;
    };
    if !out.status.success() {
        return OriginUrl::Missing;
    }
    if stdout_exceeded {
        return OriginUrl::OverLimit;
    }
    let value = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if value == "origin" {
        // Newer Git treats an empty remote URL as a reset and get-url then
        // returns the remote name. Disambiguate it from a literal URL of
        // "origin" without losing get-url's normal insteadOf expansion.
        let mut config = Command::new("git");
        config
            .arg("-C")
            .arg(root)
            .args(["config", "--null", "--get-all", "remote.origin.url"])
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0");
        let Some((configured, exceeded)) = run(&mut config, TIMEOUT, OUTPUT_LIMIT) else {
            return OriginUrl::Missing;
        };
        if exceeded {
            return OriginUrl::OverLimit;
        }
        if !configured.status.success() {
            return OriginUrl::Missing;
        }
        if configured
            .stdout
            .strip_suffix(b"\0")
            .and_then(|values| values.rsplit(|byte| *byte == 0).next())
            == Some(&b""[..])
        {
            return OriginUrl::Blank;
        }
    }
    if value.is_empty() {
        OriginUrl::Blank
    } else {
        OriginUrl::Complete(value)
    }
}
