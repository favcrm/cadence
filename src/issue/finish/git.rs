//! Git and merge-evidence probes for `issue finish`.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;

use super::*;

pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(30);

/// `git -C dir <args>`; non-zero exit is a rejected error carrying
/// stderr, like `issue::git`. `pub(crate)`: `issue reconcile` runs
/// the same bounded probes for its merge classification.
#[doc(hidden)]
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_with_env(dir, args, &[])
}

/// Ref probes used under the tracker lock must not lazily fetch from a
/// promisor remote, including on Git versions that ignore GIT_NO_LAZY_FETCH.
pub(super) fn git_local(dir: &Path, args: &[&str]) -> Result<String> {
    git_with_env(
        dir,
        args,
        &[
            ("GIT_OPTIONAL_LOCKS", OsStr::new("0")),
            ("GIT_NO_LAZY_FETCH", OsStr::new("1")),
            ("GIT_ALLOW_PROTOCOL", OsStr::new("")),
            ("GIT_TERMINAL_PROMPT", OsStr::new("0")),
        ],
    )
}

fn git_with_env(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<String> {
    let out = git_out(dir, args, env)?;
    if !out.status.success() {
        return Err(Error::rejected(format!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Resolve HEAD's branch; symbolic-ref exit 1 is Git's detached-HEAD result.
pub(crate) fn git_branch(dir: &Path) -> Result<Option<String>> {
    let args = ["symbolic-ref", "--quiet", "--short", "HEAD"];
    let out = git_out(dir, &args, &[])?;
    match out.status.code() {
        Some(0) => {
            let branch = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if branch.is_empty() {
                Err(Error::rejected(format!(
                    "git {} returned an empty branch in {}",
                    args.join(" "),
                    dir.display()
                )))
            } else {
                Ok(Some(branch))
            }
        }
        Some(1) => Ok(None),
        code => Err(Error::rejected(format!(
            "git {} failed in {} with status {:?}: {}",
            args.join(" "),
            dir.display(),
            code,
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

/// Raw bounded git output for probes that need stdout on any exit.
pub(crate) fn git_out(dir: &Path, args: &[&str], env: &[(&str, &OsStr)]) -> Result<Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (k, v) in env {
        cmd.env(k, v);
    }
    run_bounded(&mut cmd, GIT_TIMEOUT).map_err(|e| match e {
        BoundedError::Spawn(_) => Error::rejected("`git` is required and was not found on PATH"),
        e => Error::rejected(format!("git {} in {}: {e}", args.join(" "), dir.display())),
    })
}

/// The repo's default ref for merge checks: `origin/HEAD` when set,
/// else the main checkout's current branch.
pub(crate) fn default_ref(root: &Path) -> Option<String> {
    if let Ok(origin_head) = git(
        root,
        &["symbolic-ref", "refs/remotes/origin/HEAD", "--short"],
    ) {
        return Some(origin_head);
    }
    git(root, &["symbolic-ref", "--short", "HEAD"]).ok()
}

pub(crate) const INTEGRATION_UNVERIFIED: &str =
    "integration target unverified — set repos[].base or restore origin/HEAD";

/// Only local authority: safe to recompute under the tracker lock.
/// An exact PR can prove a named target even before its commit is fetched.
pub(crate) fn native_merge_target(
    root: &Path,
    lane: &str,
    configured: Option<&str>,
) -> Option<String> {
    let into = if let Some(base) = configured {
        format!(
            "refs/remotes/origin/{}",
            start::integration_branch(base).ok()?
        )
    } else if let Ok(head) = git(
        root,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    ) {
        head.starts_with("refs/remotes/origin/").then_some(head)?
    } else {
        if git(root, &["remote"]).ok()?.lines().any(|r| r == "origin") {
            return None;
        }
        let head = git(root, &["symbolic-ref", "--quiet", "HEAD"]).ok()?;
        head.starts_with("refs/heads/").then_some(head)?
    };
    (target_branch(&into) != lane).then_some(into)
}

/// The literal branch name in GitHub's PR evidence.
pub(crate) fn target_branch(into: &str) -> &str {
    into.strip_prefix("refs/remotes/origin/")
        .or_else(|| into.strip_prefix("refs/heads/"))
        .or_else(|| into.strip_prefix("origin/"))
        .unwrap_or(into)
}

/// Resolve this exact local ref, not a similarly named tag or path.
pub(crate) fn merge_target_oid(root: &Path, into: &str) -> Option<String> {
    git_local(root, &["show-ref", "--hash", "--verify", into]).ok()
}

pub(crate) fn ancestor(root: &Path, branch: &str, into: &str) -> bool {
    git(root, &["merge-base", "--is-ancestor", branch, into]).is_ok()
}

/// The tip's tree is identical to `into`'s: every tracked file and mode
/// the branch holds is already there, so deleting the ref drops history
/// only. Unlike `git cherry` or a reverse-applying diff this decomposes
/// no patches, so the shapes that fooled those (repeated lines, a
/// mode-only change, a net-zero edit, a merge driver) leave two
/// different trees and refuse.
pub(crate) fn same_tree(root: &Path, tip: &str, into: &str) -> bool {
    git_out(
        root,
        &["diff", "--quiet", "--no-ext-diff", tip, into, "--"],
        &[],
    )
    .is_ok_and(|out| out.status.success())
}

/// Why `tip` survives deletion, checked in order: plain ancestry of
/// the default ref, or a merged GitHub PR on origin's own repository
/// whose recorded head is exactly `tip` (GitHub keeps
/// `refs/pull/N/head` after a squash). Both are pinned to the SHA, so
/// the evidence and the commit a `branch -D` deletes cannot disagree.
/// CAD-2181: content inference (`git cherry`, a reverse-applying
/// diff) is NOT evidence here — repeated lines, mode-only changes,
/// merge commits, net-zero edits and merge drivers each fooled it
/// into deleting the only copy of unpushed work. That guess lives in
/// [`content_hint`], for messages and status only. `pr_head` is the
/// head branch name the `pr` arm filters on. The first match wins and
/// is reported as `merged_by`.
#[doc(hidden)]
pub fn merge_rule(root: &Path, pr_head: &str, tip: &str, into: &str) -> Option<&'static str> {
    merge_rule_at(root, pr_head, tip, into, Some(into)).map(|proof| proof.label())
}

pub(crate) enum MergeProof {
    Ancestry,
    Pr(String),
}

impl MergeProof {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Ancestry => "ancestry",
            Self::Pr(_) => "pr",
        }
    }
}

/// Local ancestry uses the captured revision. An exact PR uses the base
/// branch name and can still prove delivery before the target is fetched.
pub(crate) fn merge_rule_at(
    root: &Path,
    pr_head: &str,
    tip: &str,
    into: &str,
    revision: Option<&str>,
) -> Option<MergeProof> {
    if revision.is_some_and(|rev| ancestor(root, tip, rev)) {
        return Some(MergeProof::Ancestry);
    }
    if let Some(slug) = pr_merged(root, pr_head, tip, into) {
        return Some(MergeProof::Pr(slug));
    }
    None
}

/// Strict evidence, else the content guess. For callers that only
/// report or change tracker status and never delete: `issue
/// reconcile` classification and the dirty-lane label. Never use it
/// to authorize a delete.
pub(crate) fn merged_claim(
    root: &Path,
    pr_head: &str,
    tip: &str,
    into: &str,
) -> Option<&'static str> {
    merge_rule(root, pr_head, tip, into).or_else(|| content_hint(root, tip, into))
}

/// Content looks landed on `into`: every commit up to `tip` has a
/// patch-equivalent upstream (`git cherry`), or the combined diff
/// reverse-applies (a squash merge). A guess, forgeable by content
/// shape — a message, never a delete.
pub(crate) fn content_hint(root: &Path, tip: &str, into: &str) -> Option<&'static str> {
    // `+` = a commit with no patch-equivalent upstream.
    if let Ok(marks) = git(root, &["cherry", into, tip]) {
        if !marks.lines().any(|l| l.starts_with('+')) {
            return Some("cherry");
        }
    }
    patch_applied(root, tip, into).then_some("patch")
}

/// Squash-merge test: if the branch's combined diff against its
/// merge-base reverse-applies cleanly onto `into`'s tree, `into`
/// already holds that state. Runs against a temporary index — no
/// worktree is ever touched.
pub(crate) fn patch_applied(root: &Path, tip: &str, into: &str) -> bool {
    let Ok(base) = git(root, &["merge-base", into, tip]) else {
        return false;
    };
    // Raw stdout bytes, not `git()`'s trimmed string — `git apply`
    // rejects a patch whose final newline was stripped as corrupt.
    let diff = match git_out(root, &["diff", "--binary", &base, tip], &[]) {
        Ok(o) if o.status.success() => o.stdout,
        _ => return false,
    };
    // An empty diff means the branch contributes nothing — deleting
    // it loses no work.
    if diff.is_empty() {
        return true;
    }
    let Ok(tmp) = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
    else {
        return false;
    };
    let index = tmp.path().join("index");
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    // git_out is Ok on any exit status — the check is the exit code.
    let seeded = git_out(root, &["read-tree", into], &env)
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !seeded {
        return false;
    }
    let patch = tmp.path().join("patch");
    if std::fs::write(&patch, &diff).is_err() {
        return false;
    }
    git_out(
        root,
        &[
            "apply",
            "--check",
            "-R",
            "--cached",
            patch.to_str().unwrap(),
        ],
        &env,
    )
    .map(|o| o.status.success())
    .unwrap_or(false)
}

/// Resolve origin's GitHub repository using only local Git configuration.
pub(crate) fn origin_github_slug(root: &Path) -> Option<String> {
    let url = git_local(root, &["remote", "get-url", "origin"]).ok()?;
    cadence_core::github::origin_slug(&url).map(str::to_owned)
}

/// A merged GitHub PR counts only when its recorded head commit is
/// exactly `tip` — the name alone is not evidence (a reused branch
/// name), and a head that merely descends from or precedes `tip` does
/// not prove `tip` itself was merged. The lookup is pinned to
/// origin's own GitHub repository (`-R <slug>`), never gh's default
/// repo, and the PR's `baseRefName` must be the default ref. Any
/// failure falls through: gh is a hint, never the only authority.
fn pr_merged(root: &Path, branch: &str, tip: &str, into: &str) -> Option<String> {
    let slug = origin_github_slug(root)?;
    let base_name = target_branch(into);
    let mut cmd = Command::new("gh");
    cmd.args([
        "-R",
        &slug,
        "pr",
        "list",
        "--head",
        branch,
        "--state",
        "merged",
        "--json",
        "number,headRefOid,baseRefName,mergedAt",
        "--limit",
        "10",
    ])
    .current_dir(root);
    let out = crate::gh_guard::run(&mut cmd, Duration::from_secs(10)).ok()?;
    if !out.status.success() {
        return None;
    }
    let prs = serde_json::from_slice::<Value>(&out.stdout).ok()?;
    prs.as_array()
        .is_some_and(|prs| {
            prs.iter().any(|pr| {
                pr["headRefOid"].as_str() == Some(tip)
                    && pr["baseRefName"].as_str() == Some(base_name)
                    && pr["mergedAt"].as_str().is_some_and(|t| !t.is_empty())
            })
        })
        .then_some(slug)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// CAD-2181: a lane whose only "merged" claim is patch equivalence
    /// (`git cherry`) but which carries an unpushed merge commit with a
    /// hand edit is NOT merged — that guess is what deleted the only
    /// copy of the edit. The guess is still reported; it no longer
    /// authorizes a delete.
    #[test]
    fn merge_commit_holding_unique_content_is_not_merge_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "main"]).unwrap();
        git(
            &root,
            &["config", "user.email", "synthetic@example.invalid"],
        )
        .unwrap();
        git(&root, &["config", "user.name", "Synthetic"]).unwrap();
        fs::write(root.join("a.txt"), "base\n").unwrap();
        fs::write(root.join("b.txt"), "base\n").unwrap();
        git(&root, &["add", "a.txt", "b.txt"]).unwrap();
        git(&root, &["commit", "-m", "base"]).unwrap();

        git(&root, &["switch", "-c", "cadence/lane"]).unwrap();
        fs::write(root.join("a.txt"), "lane work\n").unwrap();
        git(&root, &["commit", "-am", "lane work"]).unwrap();

        // main moves on in another file, then the lane merges it and
        // commits with a hand edit that lives only in the merge commit.
        git(&root, &["switch", "main"]).unwrap();
        fs::write(root.join("b.txt"), "main moved on\n").unwrap();
        git(&root, &["commit", "-am", "main moved on"]).unwrap();
        git(&root, &["switch", "cadence/lane"]).unwrap();
        git(&root, &["merge", "--no-commit", "main"]).unwrap();
        fs::write(root.join("b.txt"), "hand edit only on this lane\n").unwrap();
        git(&root, &["add", "b.txt"]).unwrap();
        git(&root, &["commit", "--no-edit"]).unwrap();
        let tip = git(&root, &["rev-parse", "HEAD"]).unwrap();

        // The lane's own commit then lands on main as its own
        // patch-equivalent commit (the squash case), so `git cherry`
        // reports only `- <lane commit>` — the merge commit and its hand
        // edit are invisible to it.
        git(&root, &["switch", "main"]).unwrap();
        fs::write(root.join("a.txt"), "lane work\n").unwrap();
        git(&root, &["commit", "-am", "squash lane work"]).unwrap();

        // The old shape: content looks landed, so the lane used to be
        // swept and `branch -D` removed the only ref to the edit.
        assert_eq!(content_hint(&root, &tip, "main"), Some("cherry"));
        // The new rule: content inference is not evidence.
        assert_eq!(merge_rule(&root, "cadence/lane", &tip, "main"), None);
        // The work survives, and exists only on the lane.
        assert_eq!(
            git(&root, &["rev-parse", "--verify", "refs/heads/cadence/lane"]).unwrap(),
            tip
        );
        let on_lane = git(&root, &["show", &format!("{tip}:b.txt")]).unwrap();
        assert!(on_lane.contains("hand edit only on this lane"), "{on_lane}");
        let on_main = git(&root, &["show", "main:b.txt"]).unwrap();
        assert_eq!(on_main, "main moved on");
        assert_ne!(on_lane.trim_end(), on_main);
        // The decision `issue finish` actually makes: no deletable tip,
        // and the block that keeps the lane.
        let ev = Evidence {
            state: Branch::Open { tip: tip.clone() },
            into: Some("refs/heads/main".to_string()),
            into_sha: Some(merge_target_oid(&root, "refs/heads/main").unwrap()),
            remote_tip: None,
            remote_cmp: true,
            pr_repo: None,
            remote_note: None,
        };
        let (how, deletable, block) = survivability(&ev, &root, "cadence/lane");
        assert_eq!(how, None);
        assert_eq!(deletable, None);
        assert_eq!(
            block.as_ref().map(|b| b.tag.as_str()),
            Some("unmerged-unpushed")
        );
    }
}
