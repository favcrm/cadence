use std::path::Path;

use serde_json::Value;

use super::origin_slug;

/// The saved verdict and its PR selector. Posting does not save or change it.
pub struct QaVerdict<'a> {
    pub branch: &'a str,
    pub sha: &'a str,
    pub verdict: &'a str,
    pub task_id: &'a str,
    pub revision: i64,
    pub pr: Option<u64>,
}

/// Post the `qa-verdict` commit status only for a supported GitHub origin
/// and a PR head equal to the judged SHA. The manual script posts the same
/// context; callers own the bounded `gh` adapter and the saved verdict.
pub fn post_qa_verdict(
    repo: &Path,
    origin: &str,
    request: QaVerdict<'_>,
    run_gh: impl Fn(&Path, &[String]) -> Result<String, String>,
) -> Result<i64, String> {
    let QaVerdict {
        branch,
        sha,
        verdict,
        task_id,
        revision,
        pr,
    } = request;
    let slug = origin_slug(origin)
        .ok_or_else(|| "repo origin is not a supported GitHub remote".to_string())?;
    let (number, head) = lookup_pr(repo, slug, branch, pr, &run_gh)?;
    if head != sha {
        return Err(format!("pr head {head} is not the judged sha {sha}"));
    }
    let state = if verdict == "pass" {
        "success"
    } else {
        "failure"
    };
    let description: String = format!("{verdict} — {task_id} r{revision}")
        .chars()
        .take(140)
        .collect();
    run_gh(
        repo,
        &[
            "api".to_string(),
            "--method".to_string(),
            "POST".to_string(),
            format!("repos/{slug}/statuses/{sha}"),
            "-f".to_string(),
            "context=qa-verdict".to_string(),
            "-f".to_string(),
            format!("state={state}"),
            "-f".to_string(),
            format!("description={description}"),
        ],
    )
    .map_err(|e| format!("gh post failed: {e}"))?;
    Ok(number)
}

/// Use the named PR, or the first open PR for the branch when omitted.
fn lookup_pr(
    repo: &Path,
    slug: &str,
    branch: &str,
    pr: Option<u64>,
    run_gh: &impl Fn(&Path, &[String]) -> Result<String, String>,
) -> Result<(i64, String), String> {
    match pr {
        Some(n) => {
            let out = run_gh(
                repo,
                &[
                    "pr".to_string(),
                    "view".to_string(),
                    n.to_string(),
                    "--repo".to_string(),
                    slug.to_string(),
                    "--json".to_string(),
                    "number,headRefOid".to_string(),
                ],
            )?;
            let v: Value = serde_json::from_str(&out)
                .map_err(|e| format!("gh pr view {n}: unreadable response ({e})"))?;
            let head = v["headRefOid"]
                .as_str()
                .ok_or_else(|| format!("gh pr view {n}: no headRefOid in response"))?
                .to_string();
            Ok((n as i64, head))
        }
        None => {
            let out = run_gh(
                repo,
                &[
                    "pr".to_string(),
                    "list".to_string(),
                    "--repo".to_string(),
                    slug.to_string(),
                    "--head".to_string(),
                    branch.to_string(),
                    "--state".to_string(),
                    "open".to_string(),
                    "--json".to_string(),
                    "number,headRefOid".to_string(),
                ],
            )?;
            let v: Value = serde_json::from_str(&out)
                .map_err(|e| format!("gh pr list: unreadable response ({e})"))?;
            match v.as_array().and_then(|prs| prs.first()) {
                Some(pr) => Ok((
                    pr["number"].as_i64().unwrap_or(0),
                    pr["headRefOid"].as_str().unwrap_or_default().to_string(),
                )),
                None => Err(format!("no open PR for branch {branch}")),
            }
        }
    }
}
