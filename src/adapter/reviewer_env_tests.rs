use super::*;
use std::os::unix::fs::PermissionsExt;

// CAD-844: a reviewer's `gh` must not read the operator's saved login. It
// gets a private empty config plus, only when provisioned, a token under
// its own name; other roles are unchanged.
#[test]
fn a_reviewer_gets_a_private_empty_gh_config() {
    let state = tempfile::tempdir().unwrap();
    let agent_dir = state.path().join("agents/rev-1");
    let env = ProviderEnv::default();
    let pairs = reviewer_gh_env(&env, "reviewer", &agent_dir)
        .unwrap()
        .pairs()
        .to_vec();
    let config = pairs
        .iter()
        .find(|(name, _)| name == "GH_CONFIG_DIR")
        .expect("a reviewer is pinned");
    let path = std::path::PathBuf::from(&config.1);
    assert!(path.starts_with(&agent_dir), "{path:?}");
    assert!(
        std::fs::read_dir(&path).unwrap().next().is_none(),
        "the reviewer gh config must start empty"
    );
    assert_eq!(
        std::fs::symlink_metadata(&path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    // Both token names are pinned empty: an inherited value would
    // otherwise override the config pin and authenticate as the operator.
    for name in [
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
    ] {
        assert!(
            pairs
                .iter()
                .any(|(key, value)| key == name && value.is_empty()),
            "{name} is pinned empty when the operator provisioned nothing"
        );
    }
    assert!(reviewer_gh_env(&env, "developer", &agent_dir)
        .unwrap()
        .pairs()
        .is_empty());
    assert!(reviewer_gh_env(&env, "pm", &agent_dir)
        .unwrap()
        .pairs()
        .is_empty());
    for role in ["Reviewer", "review", "code-reviewer"] {
        assert!(
            !reviewer_gh_env(&env, role, &agent_dir)
                .unwrap()
                .pairs()
                .is_empty(),
            "a role that reads as a review is pinned whatever its spelling: {role}"
        );
    }

    env.set("CADENCE_REVIEWER_GH_TOKEN", "ghp_read_only_synthetic");
    let pairs = reviewer_gh_env(&env, "reviewer", &agent_dir)
        .unwrap()
        .pairs()
        .to_vec();
    assert!(
        pairs
            .iter()
            .any(|(name, value)| name == "GH_TOKEN" && value == "ghp_read_only_synthetic"),
        "the provisioned reviewer token is the only credential passed"
    );
    assert!(
        pairs
            .iter()
            .any(|(name, value)| name == "GITHUB_TOKEN" && value.is_empty()),
        "the generic token stays empty even when the reviewer token is set"
    );
}
