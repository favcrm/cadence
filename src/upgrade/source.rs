use super::*;
use std::cell::RefCell;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::process::Output;

/// [`ReleaseSource`] over the GitHub CLI. Every call is bounded.
pub struct Gh {
    pub program: PathBuf,
    pub repo: String,
    pub(super) candidate: RefCell<Option<ProductionCandidate>>,
}

pub(super) const GH_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const GH_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

impl Gh {
    pub fn new(repo: &str) -> Self {
        Self {
            program: PathBuf::from("gh"),
            repo: repo.to_string(),
            candidate: RefCell::new(None),
        }
    }

    fn run(&self, args: &[&str], timeout: Duration) -> Result<Output> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args).env("GH_PROMPT_DISABLED", "1");
        crate::proc::run_bounded(&mut cmd, timeout).map_err(|e| match e {
            crate::proc::BoundedError::Spawn(err) if err.kind() == ErrorKind::NotFound => {
                Error::rejected(
                    "gh (GitHub CLI) is not on PATH — install it and run `gh auth login`; \
                     `cadence upgrade` downloads CI artifacts through gh",
                )
            }
            other => Error::internal(format!("gh {}: {other}", args.join(" "))),
        })
    }

    /// Run and require exit 0; the error carries gh's stderr.
    fn run_ok(&self, args: &[&str], timeout: Duration) -> Result<Vec<u8>> {
        let out = self.run(args, timeout)?;
        if out.status.success() {
            return Ok(out.stdout);
        }
        Err(Error::internal(format!(
            "gh {} failed: {}",
            args.join(" "),
            tail(&out.stderr)
        )))
    }

    /// `gh run list` of [`WORKFLOW`] for one event, optionally on one
    /// branch.
    fn runs(&self, event: &str, branch: Option<&str>, extra: &[&str]) -> Result<Vec<Run>> {
        let mut args = vec![
            "run",
            "list",
            "--repo",
            &self.repo,
            "--workflow",
            WORKFLOW,
            "--event",
            event,
            "--json",
            "databaseId,attempt,headSha,headBranch,event,status,conclusion",
        ];
        if let Some(branch) = branch {
            args.extend_from_slice(&["--branch", branch]);
        }
        args.extend_from_slice(extra);
        let out = self.run_ok(&args, GH_TIMEOUT)?;
        parse_runs(&out)
    }
}

pub(super) fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let start = text.len().saturating_sub(600);
    let start = (start..=text.len())
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(text.len());
    text[start..].to_string()
}

/// Parse `gh run list --json databaseId,attempt,headSha,...`.
pub fn parse_runs(bytes: &[u8]) -> Result<Vec<Run>> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|e| Error::internal(format!("unreadable gh run list output: {e}")))?;
    let runs = v
        .as_array()
        .ok_or_else(|| Error::internal("gh run list did not return a list"))?;
    Ok(runs
        .iter()
        .filter_map(|r| {
            Some(Run {
                id: r["databaseId"].as_u64()?,
                attempt: r["attempt"].as_u64().unwrap_or(1),
                head_sha: r["headSha"].as_str()?.to_string(),
                head_branch: r["headBranch"].as_str().unwrap_or_default().to_string(),
                event: r["event"].as_str().unwrap_or_default().to_string(),
                status: r["status"].as_str().unwrap_or_default().to_string(),
                conclusion: r["conclusion"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

/// Parse `gh run view --json jobs`.
pub fn parse_jobs(bytes: &[u8]) -> Result<Vec<Job>> {
    let v: Value = serde_json::from_slice(bytes)
        .map_err(|e| Error::internal(format!("unreadable gh run view output: {e}")))?;
    Ok(v["jobs"]
        .as_array()
        .map(|jobs| {
            jobs.iter()
                .map(|j| Job {
                    name: j["name"].as_str().unwrap_or_default().to_string(),
                    status: j["status"].as_str().unwrap_or_default().to_string(),
                    conclusion: j["conclusion"].as_str().unwrap_or_default().to_string(),
                })
                .collect()
        })
        .unwrap_or_default())
}

impl ReleaseSource for Gh {
    fn repo(&self) -> &str {
        &self.repo
    }

    fn check_auth(&self) -> Result<()> {
        let out = self.run(&["auth", "status", "--hostname", "github.com"], GH_TIMEOUT)?;
        if out.status.success() {
            return Ok(());
        }
        Err(Error::rejected(format!(
            "gh is not authenticated for github.com — run `gh auth login` \
             (`cadence upgrade` downloads CI artifacts through gh): {}",
            tail(&out.stderr)
        )))
    }

    fn latest_green_main(&self) -> Result<Option<Run>> {
        *self.candidate.borrow_mut() = None;
        let out = self.run_ok(
            &[
                "run",
                "list",
                "--repo",
                &self.repo,
                "--workflow",
                STAGING_WORKFLOW,
                "--event",
                "workflow_dispatch",
                "--branch",
                MAIN,
                "--status",
                "success",
                "--limit",
                "1",
                "--json",
                "databaseId,attempt,headSha,headBranch,event,status,conclusion",
            ],
            GH_TIMEOUT,
        )?;
        let Some(promotion) = parse_runs(&out)?.into_iter().next() else {
            return Ok(None);
        };
        // A skipped workflow is not approval. Every job bearing either
        // gate name must have completed successfully in the latest attempt.
        let jobs = self.jobs(promotion.id)?;
        for name in ["stage", "promote"] {
            let gates: Vec<_> = jobs.iter().filter(|j| j.name == name).collect();
            if gates.is_empty()
                || gates
                    .iter()
                    .any(|j| j.status != "completed" || j.conclusion != "success")
            {
                return Err(Error::rejected(format!(
                    "production candidate run {} has no passing {name} gate",
                    promotion.id
                )));
            }
        }
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        self.download(promotion.id, "production-candidate", dir.path())?;
        let receipt = fs::read_to_string(dir.path().join("production-candidate.json"))?;
        let candidate = parse_production_candidate(&receipt, &promotion)?;
        let path = format!("repos/{}/actions/runs/{}", self.repo, candidate.ci_run_id);
        let out = self.run_ok(&["api", &path], GH_TIMEOUT)?;
        let ci: Value = serde_json::from_slice(&out)
            .map_err(|e| Error::rejected(format!("unreadable candidate CI run: {e}")))?;
        if ci["id"].as_u64() != Some(candidate.ci_run_id)
            || ci["run_attempt"].as_u64() != Some(candidate.ci_run_attempt)
            || ci["head_sha"].as_str() != Some(candidate.source_sha.as_str())
            || ci["head_branch"] != MAIN
            || ci["event"] != "push"
            || ci["path"] != ".github/workflows/ci.yml"
            || ci["status"] != "completed"
            || ci["conclusion"] != "success"
            || ci["repository"]["full_name"].as_str() != Some(self.repo.as_str())
            || ci["head_repository"]["full_name"].as_str() != Some(self.repo.as_str())
        {
            return Err(Error::rejected("production candidate CI run changed or does not match the approved artifact; stage and approve again"));
        }
        let run = Run {
            id: candidate.ci_run_id,
            attempt: candidate.ci_run_attempt,
            head_sha: candidate.source_sha.clone(),
            head_branch: MAIN.into(),
            event: "push".into(),
            status: "completed".into(),
            conclusion: "success".into(),
        };
        *self.candidate.borrow_mut() = Some(candidate);
        Ok(Some(run))
    }

    fn on_main(&self, sha: &str) -> Result<OnMain> {
        Ok(match self.compare(sha, MAIN)? {
            Some(status) if matches!(status.as_str(), "identical" | "ahead") => OnMain::Yes,
            Some(status) => OnMain::No(status),
            None => OnMain::Unknown,
        })
    }

    fn compare(&self, base: &str, head: &str) -> Result<Option<String>> {
        let path = format!("repos/{}/compare/{base}...{head}", self.repo);
        let out = self.run(&["api", &path, "--jq", ".status"], GH_TIMEOUT)?;
        if out.status.success() {
            return Ok(Some(
                String::from_utf8_lossy(&out.stdout).trim().to_string(),
            ));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("404") || err.contains("Not Found") || err.contains("No common ancestor") {
            return Ok(None);
        }
        Err(Error::internal(format!(
            "gh api {path} failed: {}",
            tail(&out.stderr)
        )))
    }

    fn main_runs(&self, sha: &str) -> Result<Vec<Run>> {
        let mut runs = self.runs("push", Some(MAIN), &["--commit", sha, "--limit", "20"])?;
        if let Some(candidate) = self.candidate.borrow().as_ref() {
            if candidate.source_sha == sha {
                runs.retain(|r| {
                    r.id == candidate.ci_run_id && r.attempt == candidate.ci_run_attempt
                });
            }
        }
        Ok(runs)
    }

    fn merge_group_runs(&self, sha: &str) -> Result<Vec<Run>> {
        self.runs("merge_group", None, &["--commit", sha, "--limit", "20"])
    }

    fn jobs(&self, run_id: u64) -> Result<Vec<Job>> {
        let id = run_id.to_string();
        let out = self.run_ok(
            &["run", "view", &id, "--repo", &self.repo, "--json", "jobs"],
            GH_TIMEOUT,
        )?;
        parse_jobs(&out)
    }

    fn artifact(&self, run_id: u64, name: &str) -> Result<ArtifactState> {
        let path = format!(
            "repos/{}/actions/runs/{run_id}/artifacts?name={name}",
            self.repo
        );
        let out = self.run_ok(&["api", &path], GH_TIMEOUT)?;
        let v: Value = serde_json::from_slice(&out)
            .map_err(|e| Error::internal(format!("unreadable artifact list: {e}")))?;
        let found = v["artifacts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["name"].as_str() == Some(name))
            .collect::<Vec<_>>();
        Ok(if found.is_empty() {
            ArtifactState::Missing
        } else if found.iter().all(|a| a["expired"].as_bool() == Some(true)) {
            ArtifactState::Expired
        } else {
            ArtifactState::Present
        })
    }

    fn download(&self, run_id: u64, name: &str, dest: &Path) -> Result<()> {
        let id = run_id.to_string();
        let dest = dest.to_string_lossy();
        self.run_ok(
            &[
                "run", "download", &id, "--repo", &self.repo, "--name", name, "--dir", &dest,
            ],
            GH_DOWNLOAD_TIMEOUT,
        )
        .map_err(|e| {
            Error::rejected(format!(
                "could not download artifact {name} from run {run_id} \
                 (expired, deleted, or no access): {e}"
            ))
        })?;
        Ok(())
    }

    fn verify_attestation(&self, binary: &Path, sha: &str) -> Result<String> {
        if let Some(candidate) = self.candidate.borrow().as_ref() {
            if candidate.source_sha == sha && sha256_file(binary)? != candidate.sha256 {
                return Err(Error::rejected("binary digest differs from the staged production candidate; stage and approve again"));
            }
        }
        let signer = format!("{}/.github/workflows/{WORKFLOW}", self.repo);
        let source_ref = format!("refs/heads/{MAIN}");
        let bin = binary.to_string_lossy();
        let args = [
            "attestation",
            "verify",
            &bin,
            "--repo",
            &self.repo,
            "--signer-workflow",
            &signer,
            "--source-ref",
            &source_ref,
            "--source-digest",
            sha,
            "--deny-self-hosted-runners",
        ];
        let out = self.run(&args, GH_TIMEOUT)?;
        if out.status.success() {
            return Ok(format!(
                "build provenance verified: repo {}, signer {signer}, {source_ref} at {sha}",
                self.repo
            ));
        }
        Err(Error::rejected(format!(
            "attestation did not verify for {} — refusing to install: {}",
            self.repo,
            tail(&out.stderr)
        )))
    }

    /// Compare subjects, when every commit is a squash merge carrying a PR
    /// number (`CAD-123: title (#456)`) and the page is not truncated.
    fn merged_titles(&self, base: &str, head: &str) -> Result<Option<Vec<String>>> {
        let path = format!("repos/{}/compare/{base}...{head}", self.repo);
        let out = self.run(
            &[
                "api",
                &path,
                "--jq",
                r#"[.commits[].commit.message | split("\n")[0]] | .[]"#,
            ],
            GH_TIMEOUT,
        )?;
        if !out.status.success() {
            return Ok(None);
        }
        let output = String::from_utf8_lossy(&out.stdout);
        let mut subjects = Vec::new();
        for subject in output.lines().map(str::trim) {
            // An unlabelled commit or a full, potentially truncated compare
            // page cannot support a complete PR summary.
            if !is_merged_pr_subject(subject) {
                return Ok(None);
            }
            subjects.push(subject.to_string());
            if subjects.len() >= 250 {
                return Ok(None);
            }
        }
        if subjects.is_empty() {
            Ok(None)
        } else {
            Ok(Some(subjects))
        }
    }

    /// `src/rollout.rs` at that sha, read as raw content, parsed for
    /// `pub const SCHEMA_VERSION: i64 = N;`. Best effort: an API failure
    /// (or a sha GitHub does not serve) answers `None`, and `--check`
    /// says the schema could not be read.
    fn schema_version(&self, sha: &str) -> Result<Option<i64>> {
        let path = format!("repos/{}/contents/src/rollout.rs?ref={sha}", self.repo);
        let out = self.run(
            &["api", "-H", "Accept: application/vnd.github.raw", &path],
            GH_TIMEOUT,
        )?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(parse_schema_version(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// A squash-merge commit subject: the PR title followed by `(#N)`.
pub fn is_merged_pr_subject(subject: &str) -> bool {
    let trimmed = subject.trim_end();
    trimmed.ends_with(')')
        && trimmed.rfind("(#").is_some_and(|at| {
            trimmed[at + 2..trimmed.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_digit())
        })
}

/// The first `pub const SCHEMA_VERSION: i64 = <n>;` in `src/rollout.rs`.
pub fn parse_schema_version(source: &str) -> Option<i64> {
    source.lines().find_map(|line| {
        let rest = line
            .trim()
            .strip_prefix("pub const SCHEMA_VERSION: i64 = ")?;
        rest.trim().trim_end_matches(';').trim().parse().ok()
    })
}

// ---------------------------------------------------------------------------
// retained offline evidence (CAD-1455)
// ---------------------------------------------------------------------------

/// The certificate SAN an in-repo GitHub Actions signer gets:
/// `https://github.com/<owner>/<repo>/.github/workflows/<workflow>@refs/heads/<ref>`.
/// It is exact (`--cert-identity`, no regex), which is stricter than the
/// historical prefix `--signer-workflow` matching.
pub(super) fn cert_identity(repo: &str, workflow: &str, source_ref: &str) -> String {
    format!("https://github.com/{repo}/.github/workflows/{workflow}@{source_ref}")
}

/// The Sigstore/GitHub trusted root the offline verifier anchors to.
/// This is a *proposed* snapshot newly captured from the installed `gh`
/// CLI's own TUF-resolved `gh attestation trusted-root` output
/// (public-good `tuf-repo-cdn.sigstore.dev` + GitHub `tuf-repo.github.com`
/// instances), not a credential and not package data: an attested
/// artifact can never supply its own trust anchor, so the package's
/// `trusted_root.jsonl` is untrusted transport data and this embedded
/// snapshot is the only root the verifier passes to
/// `--custom-trusted-root`. It is source material pending independent
/// review — its provenance and sha256 are recorded below so a reviewer
/// can re-derive it from the same official source before trusting it.
/// Refreshing it means capturing the same official source again and
/// re-pinning its sha256 in review, never trusting producer bytes.
pub const TRUSTED_ROOT_SNAPSHOT: &str = include_str!("trusted_root.jsonl");

/// SHA-256 of [`TRUSTED_ROOT_SNAPSHOT`], recorded at capture so the
/// snapshot's provenance is auditable in review.
pub const TRUSTED_ROOT_SNAPSHOT_SHA256: &str =
    "65ca537f6ed8a47fd0e560c421baa1f6c1efb8b25fc200d8c5c02c0e92eb2b9c";

/// Bounds on the package files the verifier copies into its capture
/// workspace: a receipt is a few hundred bytes, a Sigstore bundle a few
/// hundred KB at most, a manifest a few hundred bytes. Anything larger
/// is refused unread rather than streamed into memory. The binary is
/// hashed, not loaded.
pub(crate) const RECEIPT_MAX: u64 = 64 * 1024;
pub(crate) const BUNDLE_MAX: u64 = 32 * 1024 * 1024;
pub(crate) const MANIFEST_MAX: u64 = 64 * 1024;
pub(crate) const SHA_FILE_MAX: u64 = 4096;
/// `source-facts.json` holds the bounded ancestor list; the producer
/// refuses rather than truncate beyond this many entries.
pub(super) const SOURCE_FACTS_ANCESTORS_MAX: usize = 20_000;
pub(crate) const SOURCE_FACTS_MAX: u64 = 8 * 1024 * 1024;
/// The release binary is bounded too: a real build is a few hundred MB
/// at most; an absurd package member is refused before it is copied.
pub(crate) const BINARY_MAX: u64 = 512 * 1024 * 1024;

/// Copy `path` into `dest` only when it is a regular file no larger
/// than `max`, opening it without following the final symlink so a
/// package cannot point a name at outside bytes. The verified bytes are
/// what is copied; the verifier then reads only the captured copy, so a
/// mutable attacker path can never be re-read mid-check.
pub(super) fn capture_bounded(path: &Path, max: u64, dest: &Path, what: &str) -> Result<()> {
    // O_NONBLOCK alongside O_NOFOLLOW: a FIFO or device would otherwise
    // block the open before its type is ever checked. Only a regular
    // file of a bounded size is accepted, and the copy itself is hard-
    // capped so a file that grows mid-read cannot fill the disk.
    let src = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| {
            Error::rejected(format!(
                "retained package cannot read {what} ({}): {e}",
                path.display()
            ))
        })?;
    let meta = src.metadata().map_err(Error::from)?;
    if !meta.is_file() {
        return Err(Error::rejected(format!(
            "{} ({what}) is not a regular file — refusing the retained package",
            path.display()
        )));
    }
    if meta.len() == 0 || meta.len() > max {
        return Err(Error::rejected(format!(
            "{} ({what}) is {} bytes, outside the allowed 1..={max} — refusing \
             the retained package",
            path.display(),
            meta.len()
        )));
    }
    let mut dst = fs::File::create(dest)?;
    let mut src = src.take(max + 1);
    let copied = std::io::copy(&mut src, &mut dst)?;
    if copied > max {
        return Err(Error::rejected(format!(
            "{} ({what}) exceeded {max} bytes while it was captured — refusing \
             the retained package",
            path.display()
        )));
    }
    if copied != meta.len() {
        return Err(Error::rejected(format!(
            "{} ({what}) changed size while it was captured — refusing the \
             retained package",
            path.display()
        )));
    }
    dst.sync_all()?;
    Ok(())
}

/// A package captured into an owned workspace. The verifier reads and
/// hashes only these copies, never the caller's paths again. The
/// workspace is owned by [`RetainedProof`] so the captured subjects
/// stay alive and immutable for the operation — the install step can
/// consume these exact verified bytes, not re-read attacker paths.
pub struct Captured {
    pub(super) _workspace: tempfile::TempDir,
    /// The captured package directory.
    pub dir: PathBuf,
}

/// Copy the package's small entries into a fresh owned directory and
/// capture the binary by digest (it is large; the verifier re-opens
/// the captured copy for hashing and for `gh`'s subject arg).
pub(super) fn capture_package(dir: &Path) -> Result<Captured> {
    let workspace = tempfile::Builder::new()
        .prefix("cadence-retained-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let dest = workspace.path();
    for (name, max) in [
        (RECEIPT_FILE, RECEIPT_MAX),
        (PROMOTION_BUNDLE, BUNDLE_MAX),
        (BUILD_BUNDLE, BUNDLE_MAX),
        (COMPLETION_FILE, RECEIPT_MAX),
        (COMPLETION_BUNDLE, BUNDLE_MAX),
        (SOURCE_FACTS_FILE, SOURCE_FACTS_MAX),
        (SHA_FILE, SHA_FILE_MAX),
        (MANIFEST, MANIFEST_MAX),
    ] {
        capture_bounded(&dir.join(name), max, &dest.join(name), name)?;
    }
    // The binary is captured by the same bounded copy so it cannot
    // change under the verifier; it is the largest member and is only
    // hashed/run, never held in memory.
    let bin = dest.join(BINARY);
    capture_bounded(&dir.join(BINARY), BINARY_MAX, &bin, BINARY)?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    Ok(Captured {
        dir: dest.to_path_buf(),
        _workspace: workspace,
    })
}

/// A [`ReleaseSource`] that proves a retained evidence package without
/// GitHub. Its [`ReleaseSource::verify_retained`] is the offline proof;
/// every online query the trait also names (compare, run lists,
/// downloads) stays unimplemented — a retained package carries no live
/// answers, and this source never invents them. Consumers combine this
/// with the existing on-main/ancestry/lease/operator guards; it is a
/// verifier, not a full transport, until the catalogue contract lands.
pub struct OfflineGh {
    pub program: PathBuf,
    pub repo: String,
}

impl OfflineGh {
    pub fn new(repo: &str) -> Self {
        Self {
            program: PathBuf::from("gh"),
            repo: repo.to_string(),
        }
    }

    /// `gh attestation verify <subject> --bundle <bundle>
    /// --custom-trusted-root <snapshot>` under the pinned policy. The
    /// bundle makes the verification local and the embedded snapshot —
    /// not any package file — is the trust anchor, so no `gh api`,
    /// `gh run download` or login happens. `subject` is the captured
    /// copy in the verifier's workspace, never the caller's path.
    /// Returns [`BundleFacts`] read back out of the verified result.
    ///
    /// `source_digest`, when `Some`, pins `--source-digest` — the
    /// commit the attestation claims as its source (`source_sha` for
    /// the build bundle). The promotion pass leaves it unpinned:
    /// `staging.yml` signs at its own run head, which legitimately
    /// differs from the promoted `source_sha`, and the certificate is
    /// the authoritative record of which one it was.
    ///
    /// gh 2.83.2 makes `--cert-identity`/`--cert-identity-regex`/
    /// `--signer-repo`/`--signer-workflow` mutually exclusive — this
    /// verifier passes the exact `--cert-identity` SAN (which already
    /// spells `https://github.com/<repo>/.github/workflows/<wf>@ref`,
    /// pinning the signer's repository and workflow together) plus
    /// `--repo`, so `--signer-repo` must NOT be added: both flags
    /// abort before any crypto. Whether an explicit certificate
    /// `sourceRepositoryURI` binding is still required on top is being
    /// determined by an independent wrong-repo negative against the
    /// same policy; the signer commit itself is always reported from
    /// the verified certificate, never asserted by the caller.
    ///
    /// Subject binding is double-checked: `gh` proves the signature
    /// covers the subject's bytes, and [`check_subjects`] re-reads the
    /// statement's recorded subject name and digest so a bundle minted
    /// for a different artifact is never accepted.
    ///
    /// Also used by the public-client update path (`cli/client_update.rs`)
    /// to verify a published release asset's retained build bundle
    /// offline under the same pinned policy — that caller supplies its
    /// own subject inside its owned scratch dir.
    #[allow(clippy::too_many_arguments)]
    pub fn verify_bundle(
        &self,
        subject: &Path,
        bundle: &Path,
        root: &Path,
        workflow: &str,
        source_ref: &str,
        source_digest: Option<&str>,
        expect_subject: &str,
        expect_digest: &str,
        what: &str,
    ) -> Result<BundleFacts> {
        let subject = subject.to_string_lossy();
        let bundle = bundle.to_string_lossy();
        let root = root.to_string_lossy();
        let identity = cert_identity(&self.repo, workflow, source_ref);
        let mut args = vec![
            "attestation",
            "verify",
            &subject,
            "--bundle",
            &bundle,
            "--custom-trusted-root",
            &root,
            "--repo",
            &self.repo,
            "--cert-identity",
            &identity,
            "--cert-oidc-issuer",
            "https://token.actions.githubusercontent.com",
            "--source-ref",
            source_ref,
            "--deny-self-hosted-runners",
            "--format",
            "json",
        ];
        if let Some(sha) = source_digest {
            args.extend(["--source-digest", sha]);
        }
        let mut cmd = Command::new(&self.program);
        cmd.args(&args).env("GH_PROMPT_DISABLED", "1");
        let out = crate::proc::run_bounded(&mut cmd, GH_TIMEOUT).map_err(|e| match e {
            crate::proc::BoundedError::Spawn(err) if err.kind() == ErrorKind::NotFound => {
                Error::rejected(
                    "gh (GitHub CLI) is not on PATH — the offline bundle verifier needs it",
                )
            }
            other => Error::internal(format!("gh attestation verify: {other}")),
        })?;
        if !out.status.success() {
            return Err(Error::rejected(format!(
                "{what} attestation did not verify offline for {} — refusing: {}",
                self.repo,
                tail(&out.stderr)
            )));
        }
        check_subjects(&out.stdout, expect_subject, expect_digest)
            .map_err(|e| Error::rejected(format!("{what} {e}")))
    }
}

/// The authenticated facts an offline verification reports back: the
/// attestation's source-repository digest (the commit the verified
/// certificate records as its source — with the exact non-reusable
/// workflow profiles pinned here, the run's head commit) and the
/// subject digest the statement was verified over. Both come from
/// `gh`'s `--format json` `verificationResult`, never from the caller.
pub struct BundleFacts {
    /// `signature.certificate.sourceRepositoryDigest`: the source
    /// repo/run-context commit the certificate attests, meaningful as
    /// a run-head comparison only because the exact in-repo workflow
    /// profile is pinned — not a generic reusable signer-workflow id.
    pub signer_sha: String,
    pub subject_digest: String,
}

/// A retained evidence package proven offline, with its captured
/// workspace kept alive so the install step can consume the same
/// verified bytes. `source_sha` is the promoted commit the receipt
/// binds; `completion` is the attested completed-promotion receipt;
/// `facts` is the signed publication-time eligibility snapshot the
/// offline on-main/ancestry/schema guards consume.
pub struct RetainedProof {
    /// The captured package directory (owned, immutable for the op).
    pub captured: Captured,
    /// The promoted `source_sha` the receipts and manifest bind.
    pub source_sha: String,
    /// The completed-promotion receipt as parsed from the package.
    pub completion: CompletionReceipt,
    /// The signed publication-time source facts (on-main, ancestry and
    /// schema observed at promotion, never a live lookup).
    pub facts: SourceFacts,
}

/// The closed completion receipt `promotion-completion.yml` emits and
/// attests after the upstream `staging.yml` run has already succeeded.
/// It binds the proven promotion run, its head SHA (the promotion
/// signer's commit), the exact promoted receipt bytes, the promoted
/// `source_sha`/`binary_sha256`, the signed `source-facts.json` and
/// `manifest.json` digests (so neither can be swapped later), and this
/// completing run's own head — all kept distinct; no field is equated
/// with another.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompletionReceipt {
    pub schema: u64,
    pub promotion_run_id: u64,
    pub promotion_run_attempt: u64,
    pub promotion_head_sha: String,
    pub receipt_sha256: String,
    pub source_sha: String,
    pub ci_run_id: u64,
    pub ci_run_attempt: u64,
    pub binary_sha256: String,
    pub source_facts_sha256: String,
    pub manifest_sha256: String,
    pub completion_run_id: u64,
    pub completion_run_attempt: u64,
    pub completion_head_sha: String,
}

pub(super) fn completion_fields(c: &CompletionReceipt) -> bool {
    c.schema == 1
        && c.promotion_run_id != 0
        && c.promotion_run_attempt != 0
        && is_full_sha(&c.promotion_head_sha)
        && is_sha256_hex(&c.receipt_sha256)
        && is_full_sha(&c.source_sha)
        && c.ci_run_id != 0
        && c.ci_run_attempt != 0
        && is_sha256_hex(&c.binary_sha256)
        && is_sha256_hex(&c.source_facts_sha256)
        && is_sha256_hex(&c.manifest_sha256)
        && c.completion_run_id != 0
        && c.completion_run_attempt != 0
        && is_full_sha(&c.completion_head_sha)
}

/// The publication-time source facts the completed-promotion producer
/// signs: what the online path's `on_main`/`compare`/`schema_version`
/// queries answered, fixed at promotion time. `observed_main_head` is
/// the main head the producer saw when it proved ancestry; `ancestors`
/// is the bounded deduplicated commit list including `source_sha` so a
/// later no-backward check can test membership without an API;
/// `schema_version` is `SCHEMA_VERSION` in `src/rollout.rs` at
/// `source_sha`, parsed by the same rule [`parse_schema_version`] uses.
/// This is an authenticated snapshot of eligibility at publication —
/// never a live main lookup, and it cannot know a later main rewrite.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceFacts {
    pub schema: u64,
    pub source_sha: String,
    pub observed_main_head: String,
    pub ancestors: Vec<String>,
    pub schema_version: i64,
}

pub(super) fn source_facts_fields(f: &SourceFacts) -> bool {
    f.schema == 1
        && is_full_sha(&f.source_sha)
        && is_full_sha(&f.observed_main_head)
        && !f.ancestors.is_empty()
        && f.ancestors.len() <= SOURCE_FACTS_ANCESTORS_MAX
        && f.ancestors.iter().all(|a| is_full_sha(a))
        // deduplicated, ending at the candidate itself
        && f.ancestors.last().map(String::as_str) == Some(f.source_sha.as_str())
        && {
            let mut dedup = f.ancestors.clone();
            dedup.sort();
            dedup.dedup();
            dedup.len() == f.ancestors.len()
        }
}

/// Parse the closed source-facts file on its own field merits; the
/// completion receipt's `source_facts_sha256` binds its exact bytes.
pub(super) fn parse_source_facts(text: &str) -> Result<SourceFacts> {
    let facts: SourceFacts = serde_json::from_str(text)
        .map_err(|e| Error::rejected(format!("invalid source facts: {e}")))?;
    if !source_facts_fields(&facts) {
        return Err(Error::rejected("source facts fail their own schema"));
    }
    Ok(facts)
}

/// Parse the closed completion receipt on its own field merits; the
/// attestation over its exact bytes plus the captured receipt binding
/// prove it, not a live run query.
pub(super) fn parse_completion_receipt(text: &str) -> Result<CompletionReceipt> {
    let receipt: CompletionReceipt = serde_json::from_str(text)
        .map_err(|e| Error::rejected(format!("invalid completion receipt: {e}")))?;
    if !completion_fields(&receipt) {
        return Err(Error::rejected("completion receipt fails its own schema"));
    }
    Ok(receipt)
}

/// Read `gh attestation verify --format json` output: a list of verified
/// entries, each carrying `verificationResult.statement.subject` (the
/// attested artifacts) and `verificationResult.signature.certificate`
/// (populated from the OIDC token — not forgeable by the workflow). At
/// least one subject entry must name `expect_subject` with digest
/// `expect_digest`, no subject may name a *different* artifact, and all
/// certificates must agree on one source-repository digest. An entry
/// with an empty subject list is refused, not accepted vacuously.
/// Returns [`BundleFacts`] for the caller's report.
pub(super) fn check_subjects(
    out: &[u8],
    expect_subject: &str,
    expect_digest: &str,
) -> Result<BundleFacts> {
    let value: Value = serde_json::from_slice(out)
        .map_err(|e| Error::internal(format!("unreadable attestation verification output: {e}")))?;
    let entries = value
        .as_array()
        .ok_or_else(|| Error::rejected("attestation verification returned no attestation list"))?;
    if entries.is_empty() {
        return Err(Error::rejected(
            "attestation verification accepted no bundle entry — refusing",
        ));
    }
    let mut signer: Option<String> = None;
    let mut matched = false;
    for entry in entries {
        let result = &entry["verificationResult"];
        let subjects = result["statement"]["subject"]
            .as_array()
            .ok_or_else(|| Error::rejected("attestation statement carries no subject list"))?;
        if subjects.is_empty() {
            return Err(Error::rejected(
                "attestation statement carries an empty subject list — refusing",
            ));
        }
        for subject in subjects {
            let name = subject["name"].as_str().unwrap_or_default();
            let digest = subject["digest"]["sha256"].as_str().unwrap_or_default();
            if name != expect_subject || digest != expect_digest {
                return Err(Error::rejected(format!(
                    "attestation subject {name} sha256 {digest} is not the expected \
                     {expect_subject} sha256 {expect_digest} — refusing"
                )));
            }
            matched = true;
        }
        let cert = &result["signature"]["certificate"];
        let sha = cert["sourceRepositoryDigest"]
            .as_str()
            .filter(|s| is_full_sha(s))
            .ok_or_else(|| {
                Error::rejected(
                    "attestation certificate reports no full signer source-repository digest",
                )
            })?;
        match &signer {
            Some(previous) if previous != sha => {
                return Err(Error::rejected(
                    "attestation entries disagree on the source-repository commit — refusing",
                ));
            }
            _ => signer = Some(sha.to_string()),
        }
    }
    if !matched {
        return Err(Error::rejected(
            "no attestation subject matched the expected artifact — refusing",
        ));
    }
    Ok(BundleFacts {
        signer_sha: signer.expect("nonempty entries"),
        subject_digest: expect_digest.to_string(),
    })
}

impl ReleaseSource for OfflineGh {
    fn repo(&self) -> &str {
        &self.repo
    }

    fn check_auth(&self) -> Result<()> {
        // Offline verification needs no GitHub login; `gh attestation
        // verify --bundle` runs unauthenticated.
        Ok(())
    }

    fn latest_green_main(&self) -> Result<Option<Run>> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn on_main(&self, _sha: &str) -> Result<OnMain> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn compare(&self, _base: &str, _head: &str) -> Result<Option<String>> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn main_runs(&self, _sha: &str) -> Result<Vec<Run>> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn merge_group_runs(&self, _sha: &str) -> Result<Vec<Run>> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn jobs(&self, _run_id: u64) -> Result<Vec<Job>> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn artifact(&self, _run_id: u64, _name: &str) -> Result<ArtifactState> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn download(&self, _run_id: u64, _name: &str, _dest: &Path) -> Result<()> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn verify_attestation(&self, _binary: &Path, _sha: &str) -> Result<String> {
        Err(Error::rejected(OFFLINE_NO_LIVE))
    }

    fn merged_titles(&self, _base: &str, _head: &str) -> Result<Option<Vec<String>>> {
        Ok(None)
    }

    fn schema_version(&self, _sha: &str) -> Result<Option<i64>> {
        Ok(None)
    }

    /// Prove a retained package's bytes offline, in order:
    ///
    /// 1. the package is copied into an owned capture workspace
    ///    (`O_NOFOLLOW|O_NONBLOCK`, bounded hard-read-capped files,
    ///    size-rechecked), and only the captured bytes are ever read,
    ///    hashed or handed to `gh`;
    /// 2. the captured receipt parses as the closed
    ///    [`ProductionCandidate`] and its `sha256` names the captured
    ///    binary's bytes;
    /// 3. the promotion bundle — `staging.yml` at `refs/heads/main` —
    ///    is verified against the embedded trusted-root snapshot over
    ///    the receipt's exact captured bytes; the certificate's signer
    ///    commit is reported, not pinned to `source_sha`;
    /// 4. the captured `cadence.sha256` and `manifest.json` agree with
    ///    the receipt's `sha256`/`source_sha`;
    /// 5. the build bundle — `ci.yml` at `refs/heads/main` on
    ///    `source_sha` as `--source-digest` — attests the binary's
    ///    exact captured bytes;
    /// 6. the completion receipt parses as its closed schema, binds
    ///    the same `source_sha`/receipt/binary digests and promotion
    ///    run, and its `promotion-completion.yml` bundle verifies over
    ///    the captured completion bytes — proving the promotion run
    ///    *concluded successfully*, not just that it ran.
    ///
    /// Only then is the binary verified to the CI build *and* to a
    /// completed approved production promotion. A build signature
    /// alone, a mid-run receipt alone, or a valid signature over
    /// tampered/unsigned metadata all refuse — and so does a missing
    /// or unverifiable completion receipt. The returned
    /// [`RetainedProof`] owns the captured workspace so the install
    /// step can consume the identical verified bytes; no path is
    /// re-read after capture.
    fn verify_retained(&self, dir: &Path) -> Result<RetainedProof> {
        let captured = capture_package(dir)?;
        let pkg = captured.dir.clone();
        // The embedded snapshot is the trust anchor; write it into the
        // workspace for `gh --custom-trusted-root`. The package's own
        // trusted_root.jsonl is transport data and is never read here.
        let root = pkg.join(".trusted-root.jsonl");
        fs::write(&root, TRUSTED_ROOT_SNAPSHOT)?;
        let binary = pkg.join(BINARY);
        let receipt_path = pkg.join(RECEIPT_FILE);
        let receipt_bytes = fs::read(&receipt_path)?;
        let receipt_sha = sha256_bytes(&receipt_bytes);
        let candidate = parse_retained_candidate(&String::from_utf8_lossy(&receipt_bytes))?;
        let digest = sha256_file(&binary)?;
        if candidate.sha256 != digest {
            return Err(Error::rejected(format!(
                "retained receipt binds sha256 {} but the package binary hashes to {digest} — \
                 refusing; the package does not hold the promoted bytes",
                candidate.sha256
            )));
        }
        let main_ref = format!("refs/heads/{MAIN}");
        // One promotion verification: crypto + exact staging.yml/main
        // cert identity + signer-repo + runner policy against the
        // embedded root. The certificate's source-repository digest is
        // the authentic run-head fact reported back.
        let promotion = self.verify_bundle(
            &receipt_path,
            &pkg.join(PROMOTION_BUNDLE),
            &root,
            STAGING_WORKFLOW,
            &main_ref,
            None,
            RECEIPT_FILE,
            &receipt_sha,
            "promotion",
        )?;
        // The completed-promotion receipt is the eligibility proof the
        // mid-run receipt cannot give: it must parse, bind the same
        // promotion run, source and digests, and its own
        // promotion-completion.yml bundle must verify over its captured
        // bytes. Missing or unverifiable completion refuses the whole
        // package — a catalogue or the mid-run receipt alone never
        // stands in for completed eligibility.
        let completion_path = pkg.join(COMPLETION_FILE);
        let completion_bytes = fs::read(&completion_path).map_err(|e| {
            Error::rejected(format!(
                "retained package has no completed-promotion receipt ({}): {e} — \
                 refusing; the promotion's final success is unproven",
                completion_path.display()
            ))
        })?;
        let completion_sha = sha256_bytes(&completion_bytes);
        let completion_receipt =
            parse_completion_receipt(&String::from_utf8_lossy(&completion_bytes))?;
        if completion_receipt.source_sha != candidate.source_sha
            || completion_receipt.promotion_run_id != candidate.promotion_run_id
            || completion_receipt.promotion_run_attempt != candidate.promotion_run_attempt
            || completion_receipt.receipt_sha256 != receipt_sha
            || completion_receipt.binary_sha256 != digest
            || completion_receipt.ci_run_id != candidate.ci_run_id
            || completion_receipt.ci_run_attempt != candidate.ci_run_attempt
        {
            return Err(Error::rejected(
                "completion receipt does not bind the same promotion run, source and \
                 digests as the attested candidate — refusing",
            ));
        }
        // The promotion and completion runs are distinct commits and
        // neither needs to equal source_sha; but each receipt's
        // recorded head must match its verified certificate's
        // source-repository digest exactly, so a receipt naming
        // another commit refuses.
        if completion_receipt.promotion_head_sha != promotion.signer_sha {
            return Err(Error::rejected(
                "completion receipt's promotion head differs from the attested \
                 staging.yml run-head commit — refusing",
            ));
        }
        let completion = self.verify_bundle(
            &completion_path,
            &pkg.join(COMPLETION_BUNDLE),
            &root,
            COMPLETION_WORKFLOW,
            &main_ref,
            None,
            COMPLETION_FILE,
            &completion_sha,
            "completion",
        )?;
        // The certificate is authoritative for the completing run's
        // head; the receipt's recorded head must match it, so a receipt
        // claiming another commit refuses.
        if completion_receipt.completion_head_sha != completion.signer_sha {
            return Err(Error::rejected(
                "completion receipt's recorded head differs from its attested \
                 run-head commit — refusing",
            ));
        }
        // The signed publication-time facts are what the offline
        // on-main/ancestry/schema guards consume: their captured bytes
        // must hash to the digest the completion receipt binds, then
        // parse closed and name the same source. The manifest's
        // captured bytes must likewise hash to its bound digest before
        // its contents are trusted.
        let facts_path = pkg.join(SOURCE_FACTS_FILE);
        let facts_bytes = fs::read(&facts_path).map_err(|e| {
            Error::rejected(format!(
                "retained package has no source facts ({}): {e} — refusing; \
                 publication-time eligibility is unproven",
                facts_path.display()
            ))
        })?;
        if sha256_bytes(&facts_bytes) != completion_receipt.source_facts_sha256 {
            return Err(Error::rejected(
                "source facts digest does not match the attested completion receipt — refusing",
            ));
        }
        let facts = parse_source_facts(&String::from_utf8_lossy(&facts_bytes))?;
        if facts.source_sha != candidate.source_sha {
            return Err(Error::rejected(
                "source facts name a different candidate than the attested receipt — refusing",
            ));
        }
        let manifest_path = pkg.join(MANIFEST);
        let manifest_bytes = fs::read(&manifest_path)?;
        if sha256_bytes(&manifest_bytes) != completion_receipt.manifest_sha256 {
            return Err(Error::rejected(
                "manifest digest does not match the attested completion receipt — refusing",
            ));
        }
        self.verify_bundle(
            &binary,
            &pkg.join(BUILD_BUNDLE),
            &root,
            WORKFLOW,
            &main_ref,
            Some(&candidate.source_sha),
            BINARY,
            &candidate.sha256,
            "build",
        )?;
        let recorded = check_sha256(&binary, &pkg.join(SHA_FILE))?;
        if recorded != candidate.sha256 {
            return Err(Error::rejected(format!(
                "{SHA_FILE} records {recorded}, the attested receipt binds {} — refusing",
                candidate.sha256
            )));
        }
        check_manifest(&manifest_path, &candidate.source_sha, &recorded)?;
        Ok(RetainedProof {
            captured,
            source_sha: candidate.source_sha.clone(),
            completion: completion_receipt,
            facts,
        })
    }
}

pub(super) const OFFLINE_NO_LIVE: &str =
    "a retained offline source answers no live GitHub queries — refusing; \
     online checks (on-main, run history, downloads) need the GitHub source";

pub(super) fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::new().chain_update(bytes).finalize())
}

// ---------------------------------------------------------------------------
// install layout
// ---------------------------------------------------------------------------
