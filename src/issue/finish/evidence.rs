//! Branch evidence and survivability for `issue finish`.

use super::*;

/// Where the target's branch stands for survivability — one
/// `rev-parse` + `merge_rule` pair feeds both the finish guard and
/// the `--merged` sweep's candidate filter. The variants carry the
/// tip they were computed against so a `branch -D` can be bound to
/// exactly the commit the evidence covered.
pub(crate) enum Branch {
    /// No branch ref recorded, or the recorded ref no longer exists.
    Gone,
    /// CAD-275: zero commits beyond the commit the branch was cut
    /// from — the lane has not started, so nothing on it is merged
    /// (its tip sitting on the default branch proves nothing). Never
    /// a sweep candidate; an explicit finish needs `--force`. `tip`
    /// is deletable: the branch holds no work.
    NotStarted { tip: String },
    /// The ref exists but `merge_rule` does not land — the tip's
    /// commits are covered by no evidence and the branch is never
    /// deleted.
    Open { tip: String },
    /// Merged into the repo's default branch — `merged_by` names
    /// how, `tip` is the commit the evidence was verified against.
    Merged { how: &'static str, tip: String },
}

/// Everything the merge/push evidence was computed AGAINST, recorded
/// in the unlocked probe so the locked phase can prove nothing moved
/// without re-running `gh` or `fetch` while holding writers out:
/// the branch tip, the default ref (name AND commit — either can
/// change mid-probe), and the remote-tracking tip. `remote_tip` is
/// fetch-fresh under `--remote`, else the tracking ref as it stands.
/// `remote_cmp` is false only when a `--remote` fetch could not
/// prove the remote ref — there is no freshness to defend, the note
/// explains, and the delete is skipped. `remote_note` is that note.
pub(crate) struct Evidence {
    pub(crate) state: Branch,
    pub(crate) into: Option<String>,
    pub(crate) into_sha: Option<String>,
    pub(crate) pr_repo: Option<String>,
    pub(crate) remote_tip: Option<String>,
    pub(crate) remote_cmp: bool,
    pub(crate) remote_note: Option<String>,
}

/// The branch's tip once: `rev-parse refs/heads/<branch>`.
pub(crate) fn branch_tip(root: &Path, branch: &str) -> Option<String> {
    if branch.is_empty() {
        return None;
    }
    git_local(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .ok()
}

/// Where `branch` was cut: the oldest entry of its reflog — `branch:
/// Created from …` for every lane `issue start` mints. `None` when
/// the reflog is gone (expired or disabled): the merge rules decide.
pub(crate) fn fork_point(root: &Path, branch: &str) -> Option<String> {
    let log = git(
        root,
        &[
            "reflog",
            "show",
            "--format=%H",
            &format!("refs/heads/{branch}"),
        ],
    )
    .ok()?;
    log.lines()
        .last()
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// CAD-275: zero commits beyond `git merge-base <tip> <fork point>`
/// — the branch still sits where it was cut (or behind it). Measured
/// against the fork point, not the default branch: a lane merged by
/// fast-forward also has no commits beyond the default branch, yet it
/// did start.
pub(crate) fn not_started(root: &Path, branch: &str, tip: &str) -> bool {
    let Some(fork) = fork_point(root, branch) else {
        return false;
    };
    git(root, &["rev-list", "--count", &format!("{fork}..{tip}")]).is_ok_and(|n| n == "0")
}

/// The tracking tip once: `rev-parse refs/remotes/origin/<branch>`.
pub(crate) fn tracking_tip(root: &Path, branch: &str) -> Option<String> {
    git_local(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{branch}"),
        ],
    )
    .ok()
}

/// Resolve every input the finish decision needs — all in the
/// unlocked probe. Under `--remote` the tracking ref is fetched
/// first: the remote gate and the delete's lease must evaluate the
/// server's CURRENT tip, never a stale view. A fetch that cannot
/// prove the remote ref (unreachable, or the branch gone there)
/// yields no tip — the delete is skipped and `remote_note` says why;
/// a stale tracking ref is never read as evidence.
pub(crate) fn evidence(t: &Target, remote: bool) -> Evidence {
    let tip = branch_tip(&t.root, &t.branch);
    let (into, into_sha) = t.merge_target();
    let mut pr_repo = None;
    let state = match tip {
        None => Branch::Gone,
        Some(tip) if not_started(&t.root, &t.branch, &tip) => Branch::NotStarted { tip },
        Some(tip) => match into
            .as_deref()
            .and_then(|into| merge_rule_at(&t.root, &t.branch, &tip, into, into_sha.as_deref()))
        {
            Some(proof) => {
                let how = proof.label();
                if let MergeProof::Pr(slug) = proof {
                    pr_repo = Some(slug);
                }
                Branch::Merged { how, tip }
            }
            None => Branch::Open { tip },
        },
    };
    let (remote_tip, remote_cmp, remote_note) = if t.branch.is_empty() {
        (None, false, None)
    } else if remote {
        // An explicit refspec, not a bare branch name: the tracking ref
        // updates even when `remote.origin.fetch` does not map it (a
        // single-branch clone), so the gate and the lease never read a
        // stale tip. `--` ends option parsing before any tracker value.
        let refspec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", t.branch);
        match git_out(&t.root, &["fetch", "--", "origin", &refspec], &[]) {
            Ok(o) if o.status.success() => (tracking_tip(&t.root, &t.branch), true, None),
            Ok(o) if String::from_utf8_lossy(&o.stderr).contains("couldn't find remote ref") => (
                None,
                false,
                Some(format!(
                    "no 'origin/{}' on the remote — nothing deleted",
                    t.branch
                )),
            ),
            _ => (
                None,
                false,
                Some(format!(
                    "cannot reach origin to refresh 'origin/{}' — remote kept",
                    t.branch
                )),
            ),
        }
    } else {
        (tracking_tip(&t.root, &t.branch), true, None)
    };
    Evidence {
        state,
        into,
        into_sha,
        pr_repo,
        remote_tip,
        remote_cmp,
        remote_note,
    }
}

/// Survivability for `branch` in `root` from recorded `evidence`:
/// `merged_by` names the merge evidence; `tip` is the commit a
/// `branch -D` may delete — `Some` only when evidence (merge rule or
/// a pushed remote ref) covers it. A tip with uncovered commits
/// yields the `unmerged-unpushed` block and NO deletable tip — the
/// branch is never deleted. Takes the two fields it reads, not the
/// whole `Target`, so the decision is testable on its own.
pub(crate) fn survivability(
    ev: &Evidence,
    root: &Path,
    branch: &str,
) -> (Option<&'static str>, Option<String>, Option<Block>) {
    match &ev.state {
        Branch::Merged { how, tip } => (Some(*how), Some(tip.clone()), None),
        // No work on the branch — deleting it loses nothing. Whether
        // the lane may be finished at all is `inspect`'s `not-started`
        // block, not survivability.
        Branch::NotStarted { tip } => (None, Some(tip.clone()), None),
        Branch::Open { tip } => {
            let pushed = ev
                .remote_tip
                .as_deref()
                .is_some_and(|r| ancestor(root, tip, r));
            // CAD-2181 acceptance 3: a squash merge that dropped no
            // content still releases. The final trees are identical, so
            // every file and mode the branch holds is already in the
            // default ref and a delete loses history, never work. This
            // decomposes no patches — the shapes that fooled `git cherry`
            // (repeated lines, a mode-only change, a net-zero edit, a
            // merge driver) leave two different trees, which refuse.
            let landed = ev
                .into_sha
                .as_deref()
                .is_some_and(|into| same_tree(root, tip, into));
            if pushed || landed {
                // The work is on the remote or already in the default
                // ref — deleting the local ref loses nothing.
                (None, Some(tip.clone()), None)
            } else {
                (
                    None,
                    None,
                    Some(Block {
                        tag: "unmerged-unpushed".to_string(),
                        reason: if ev.into.is_none() {
                            format!("Branch '{branch}' is unpushed: {INTEGRATION_UNVERIFIED}")
                        } else {
                            format!(
                                "Branch '{branch}' is neither merged into the integration \
                                 branch nor pushed — its work would be lost. Merge or \
                                 push it, or pass --force"
                            )
                        },
                    }),
                )
            }
        }
        Branch::Gone => (None, None, None),
    }
}

/// Phase-2 staleness for the probe's evidence — all local
/// `rev-parse`s, no fetch/gh/rpc under the lock. Any input the
/// probe's evidence depended on moving mid-probe makes the probe
/// stale: refuse with "retry" rather than re-run network checks
/// while holding writers out. A remote-side move the tracking ref
/// cannot see is covered by the leased delete instead.
pub(crate) fn stale_evidence_reason(
    root: &Path,
    branch: &str,
    ev: &Evidence,
    current_target: impl FnOnce() -> (Option<String>, Option<String>),
) -> Option<String> {
    if let Some(repo) = &ev.pr_repo {
        if !origin_github_slug(root).is_some_and(|current| current.eq_ignore_ascii_case(repo)) {
            return Some(
                "origin GitHub repository changed or is unknown during finish — retry".to_string(),
            );
        }
    }
    if !branch.is_empty() {
        let tip_now = branch_tip(root, branch);
        let ev_tip = match &ev.state {
            Branch::Merged { tip, .. } | Branch::Open { tip } | Branch::NotStarted { tip } => {
                Some(tip.clone())
            }
            Branch::Gone => None,
        };
        if tip_now != ev_tip {
            return Some(format!("branch '{branch}' tip moved during finish — retry"));
        }
        if ev.remote_cmp && tracking_tip(root, branch) != ev.remote_tip {
            return Some(format!("'origin/{branch}' moved during finish — retry"));
        }
    }
    let (into_now, into_sha_now) = current_target();
    if into_now != ev.into {
        return Some("the integration target changed during finish — retry".to_string());
    }
    if into_sha_now != ev.into_sha {
        return Some("the integration target moved during finish — retry".to_string());
    }
    None
}

/// Atomically delete `branch` iff its tip is exactly `tip` —
/// `update-ref -d <ref> <tip>` is the compare-and-delete: a tip that
/// moved (or a ref that vanished) fails and keeps its commits.
pub(crate) fn delete_branch_at(root: &Path, branch: &str, tip: &str) -> bool {
    git(
        root,
        &["update-ref", "-d", &format!("refs/heads/{branch}"), tip],
    )
    .is_ok()
}

/// Delete `origin/<branch>` leased on `expect` — the tip the probe
/// proved covered. `--force-with-lease=<ref>:<expect>` makes the
/// server refuse when its ref moved since the fetch: an origin-ahead
/// branch is never deleted by a stale view. The empty-src refspec
/// deletes the ref.
pub(crate) fn remote_delete(root: &Path, branch: &str, expect: &str) -> Result<()> {
    git(
        root,
        &[
            "push",
            &format!("--force-with-lease=refs/heads/{branch}:{expect}"),
            "--",
            "origin",
            &format!(":refs/heads/{branch}"),
        ],
    )
    .map(|_| ())
}

/// Phase-2 staleness: a retargeted pair or a newly recorded in-scope
/// message ref means the unlocked probe is stale — even --force does
/// not retarget a probe. Returns the retry reason when stale.
pub(crate) fn stale_probe_reason(probe: &Target, t: &Target) -> Option<String> {
    if t.wt_dir != probe.wt_dir || t.branch != probe.branch {
        Some(format!(
            "{}'s worktree/branch refs changed during finish — retry",
            t.front.id
        ))
    } else if !t.msg_refs.is_subset(&probe.msg_refs) {
        Some("A dispatch was recorded during finish — retry".to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A lane whose work main received as a squash: the lane commit is
    /// not an ancestor of main, and content inference no longer counts
    /// as merge evidence (CAD-2181).
    fn squash_merged_lane() -> (tempfile::TempDir, PathBuf, String) {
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
        git(&root, &["add", "a.txt"]).unwrap();
        git(&root, &["commit", "-m", "base"]).unwrap();
        git(&root, &["switch", "-c", "cadence/lane"]).unwrap();
        fs::write(root.join("a.txt"), "lane work\n").unwrap();
        git(&root, &["commit", "-am", "lane work"]).unwrap();
        let tip = git(&root, &["rev-parse", "HEAD"]).unwrap();
        git(&root, &["switch", "main"]).unwrap();
        fs::write(root.join("a.txt"), "lane work\n").unwrap();
        git(&root, &["commit", "-am", "squash lane work"]).unwrap();
        (tmp, root, tip)
    }

    fn evidence(root: &Path, tip: &str, remote: Option<&str>) -> Evidence {
        Evidence {
            state: Branch::Open {
                tip: tip.to_string(),
            },
            into: Some("refs/heads/main".to_string()),
            into_sha: Some(merge_target_oid(root, "refs/heads/main").unwrap()),
            remote_tip: remote.map(str::to_string),
            remote_cmp: true,
            pr_repo: None,
            remote_note: None,
        }
    }

    /// CAD-2181 acceptance 3: a plain squash merge keeps releasing when
    /// the lane's tip is on origin — the delete removes a local ref, not
    /// the work. The content guess is gone; survival is the evidence.
    #[test]
    fn a_pushed_squash_merged_lane_still_releases() {
        let (_tmp, root, tip) = squash_merged_lane();
        assert_eq!(merge_rule(&root, "cadence/lane", &tip, "main"), None);
        let ev = evidence(&root, &tip, Some(&tip));
        let (how, deletable, block) = survivability(&ev, &root, "cadence/lane");
        assert_eq!(how, None);
        assert_eq!(deletable.as_deref(), Some(tip.as_str()));
        assert!(block.is_none(), "{:?}", block.map(|b| b.tag));
    }

    /// CAD-2181 acceptance 3, the plain case: a lane squashed into the
    /// default ref with nothing of its own left to lose releases even
    /// though it was never pushed and has no PR — its tree is already
    /// the default ref's.
    #[test]
    fn a_squash_merged_lane_with_no_unique_content_releases() {
        let (_tmp, root, tip) = squash_merged_lane();
        let ev = evidence(&root, &tip, None);
        let (how, deletable, block) = survivability(&ev, &root, "cadence/lane");
        assert_eq!(how, None);
        assert_eq!(deletable.as_deref(), Some(tip.as_str()));
        assert!(block.is_none(), "{:?}", block.map(|b| b.tag));
    }

    /// The one case kept: content the default ref does not have, and
    /// nothing durable holding it.
    #[test]
    fn a_lane_with_unique_content_and_no_durable_copy_is_kept() {
        let (_tmp, root, _) = squash_merged_lane();
        git(&root, &["switch", "cadence/lane"]).unwrap();
        fs::write(root.join("only-here.txt"), "unique\n").unwrap();
        git(&root, &["add", "only-here.txt"]).unwrap();
        git(&root, &["commit", "-m", "work only on the lane"]).unwrap();
        let tip = git(&root, &["rev-parse", "HEAD"]).unwrap();
        let ev = evidence(&root, &tip, None);
        let (how, deletable, block) = survivability(&ev, &root, "cadence/lane");
        assert_eq!(how, None);
        assert_eq!(deletable, None);
        assert_eq!(
            block.as_ref().map(|b| b.tag.as_str()),
            Some("unmerged-unpushed")
        );
    }
}
