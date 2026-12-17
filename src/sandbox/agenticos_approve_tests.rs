use super::*;

#[test]
fn pending_approvals_selects_only_exact_waiting_states() {
    let runs = json!({"runs": [
        {"id": "run-a", "state": "awaiting_approval", "snapshot_digest": "sha256:a"},
        {"id": "run-b", "state": "approved", "snapshot_digest": "sha256:b"},
        {"id": "run-c", "state": "awaiting_approval"},
    ]});
    let effects = json!({"effects": [
        {"effect_id": "eff-a", "state": "waiting", "digest": "sha256:c"},
        {"effect_id": "eff-b", "state": "waiting", "digest": "sha256:d"},
        {"effect_id": "eff-c", "state": "approved", "digest": "sha256:e"},
        {"id": "eff-d", "state": "waiting"},
    ]});
    let pending = pending_approvals(&runs, &effects);
    assert_eq!(
        pending.runs,
        vec![("run-a".to_owned(), "sha256:a".to_owned())]
    );
    assert_eq!(
        pending.effects,
        vec![
            ("eff-a".to_owned(), "sha256:c".to_owned()),
            ("eff-b".to_owned(), "sha256:d".to_owned()),
        ]
    );
    assert_eq!(pending.skipped_runs.len(), 1);
    assert_eq!(pending.skipped_effects.len(), 1);
}
