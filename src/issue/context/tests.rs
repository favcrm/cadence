use super::*;
use std::path::PathBuf;

#[test]
fn paths_are_document_only_and_traversal_free() {
    for bad in [
        "../secret.md",
        "/tmp/read.md",
        "docs\\secret.md",
        "docs/.env.md",
        "target/build.md",
        "docs/data.json",
        "docs/../CHARTER.md",
        "docs/guide.adoc",
        "docs/guide.MD",
        "docs/*.md",
    ] {
        assert!(path_error(bad).is_some(), "accepted {bad}");
    }
    assert!(path_error("docs/CHARTER.md").is_none());
}

#[test]
fn ids_and_manifest_duplicates_are_bounded() {
    assert!(id_error("bad--id").is_some());
    assert!(id_error("scope").is_none());
    let manifest = ContextManifest {
        schema: 1,
        project: "cadence".to_string(),
        agent_delivery: false,
        documents: vec![
            ManifestDocument {
                id: "scope".to_string(),
                kind: "scope".to_string(),
                path: "docs/CHARTER.md".to_string(),
                title: "Scope".to_string(),
                required: true,
                roles: vec![],
            },
            ManifestDocument {
                id: "scope".to_string(),
                kind: "scope".to_string(),
                path: "docs/CHARTER.md".to_string(),
                title: "Scope".to_string(),
                required: true,
                roles: vec![],
            },
        ],
    };
    let errors = validate_manifest(&manifest, "cadence");
    assert!(errors.iter().any(|error| error.contains("duplicate")));
}

#[test]
fn manifest_roles_store_devops_and_accept_legacy_ops() {
    let yaml = "schema: 1\nproject: cadence\ndocuments:\n  - id: release\n    kind: release\n    path: docs/release.md\n    title: Release\n    required: false\n    roles: [pm, ops, devops]\n";
    let manifest: ContextManifest = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(manifest.documents[0].roles, ["pm", "devops", "devops"]);
    assert!(validate_manifest(&manifest, "cadence").is_empty());

    // The stored form round-trips as `devops`; `ops` never comes back.
    let written = serde_yaml::to_string(&manifest).unwrap();
    assert!(!written.contains("- ops"), "{written}");
    let reread: ContextManifest = serde_yaml::from_str(&written).unwrap();
    assert_eq!(reread.documents[0].roles, ["pm", "devops", "devops"]);
    assert!(validate_manifest(&reread, "cadence").is_empty());
}

#[test]
fn manifest_rejects_unknown_roles_without_rewriting_them() {
    let yaml = "schema: 1\nproject: cadence\ndocuments:\n  - id: release\n    kind: release\n    path: docs/release.md\n    title: Release\n    required: false\n    roles: [operations]\n";
    let manifest: ContextManifest = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(manifest.documents[0].roles, ["operations"]);
    let errors = validate_manifest(&manifest, "cadence");
    assert_eq!(errors, ["release: unsupported role"]);
}

#[test]
fn tracked_manifest_uses_devops_and_validates() {
    let text = include_str!("../../../docs/cadence/project-context.yaml");
    assert!(!text.contains(" ops"), "manifest still writes ops");
    let manifest: ContextManifest = serde_yaml::from_str(text).unwrap();
    assert_eq!(
        validate_manifest(&manifest, "cadence"),
        Vec::<String>::new()
    );
    assert!(manifest
        .documents
        .iter()
        .any(|document| document.roles.iter().any(|role| role == "devops")));
}

#[test]
fn response_bound_shortens_json_without_dropping_document_metadata() {
    let documents = (0..MAX_MANIFEST_ENTRIES)
        .map(|index| {
            json!({
                "id": format!("doc-{index}"),
                "kind": "spec",
                "path": format!("docs/doc-{index}.md"),
                "title": "bounded document",
                "required": false,
                "selected": true,
                "selection_reason": "optional-default",
                "state": "ready",
                "bytes": MAX_DOCUMENT_BYTES,
                "excerpt": "x".repeat(MAX_EXCERPT_BYTES),
                "truncated": false,
            })
        })
        .collect::<Vec<_>>();
    let capped = cap_response(json!({
        "documents": documents,
        "limits": limits_json(false),
    }));
    let bytes = serde_json::to_vec_pretty(&capped).unwrap();
    assert!(bytes.len() <= MAX_RESPONSE_BYTES);
    assert_eq!(capped["limits"]["response_truncated"], true);
    assert_eq!(
        capped["documents"].as_array().unwrap().len(),
        MAX_MANIFEST_ENTRIES
    );
    assert!(capped["documents"]
        .as_array()
        .unwrap()
        .iter()
        .all(|document| document.get("id").is_some()));
    // The same budget keeps a bounded excerpt of every document: no
    // document is drained while another keeps its full text.
    let excerpts: Vec<usize> = capped["documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|document| document["excerpt"].as_str().unwrap().len())
        .collect();
    let widest = *excerpts.iter().max().unwrap();
    let narrowest = *excerpts.iter().min().unwrap();
    assert!(narrowest > 0, "{excerpts:?}");
    assert!(widest <= narrowest * 2, "{excerpts:?}");
}

/// A single untrusted memory id can exceed the whole response budget. It
/// is dropped with its count kept, and the document excerpt survives.
#[test]
fn response_bound_drops_oversized_withheld_memory_before_excerpts() {
    let capped = cap_response(json!({
        "project": "bounded",
        "state": "ready",
        "manifest": {"path": DEFAULT_MANIFEST_PATH, "state": "ready", "revision": "a".repeat(40), "errors": []},
        "snapshot": {"head_revision": "a".repeat(40)},
        "documents": [{
            "id": "scope", "kind": "scope", "path": "docs/scope.md", "title": "scope",
            "required": true, "selected": true, "selection_reason": "required",
            "state": "ready", "bytes": 11, "excerpt": "SCOPE-BODY\n", "truncated": false,
        }],
        "memories": {
            "included": [], "lessons": "",
            "withheld": [{"id": "z".repeat(MAX_RESPONSE_BYTES + 1), "status": "proposed", "reason": "review blocked"}],
            "withheld_total": 1, "withheld_omitted": 0,
            "load_errors": [], "load_errors_total": 0, "load_errors_omitted": 0,
            "matched_total": 0,
        },
        "limits": limits_json(false),
    }));
    assert!(bounded_len(&capped) <= MAX_RESPONSE_BYTES);
    assert_eq!(capped["state"], "ready");
    assert_eq!(capped["limits"]["response_truncated"], true);
    assert_eq!(capped["documents"][0]["excerpt"], "SCOPE-BODY\n");
    assert!(capped["memories"]["withheld"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(capped["memories"]["withheld_total"], 1);
    assert_eq!(capped["memories"]["withheld_omitted"], 1);
}

/// When the payload cannot fit even with every optional section dropped,
/// the response fails closed: state and counts, never oversized bytes.
#[test]
fn response_bound_fails_closed_when_metadata_cannot_fit() {
    let capped = cap_response(json!({
        "project": "bounded",
        "state": "ready",
        "manifest": {
            "path": DEFAULT_MANIFEST_PATH, "state": "ready", "revision": "a".repeat(40),
            "entry_count": 1, "errors": [],
        },
        "snapshot": {"head_revision": "a".repeat(40)},
        "documents": [{
            "id": "scope", "kind": "scope", "path": "docs/scope.md",
            "title": "t".repeat(MAX_RESPONSE_BYTES), "required": true, "selected": true,
            "selection_reason": "required", "state": "ready", "bytes": 11,
            "excerpt": "", "truncated": true,
        }],
        "memories": empty_memories(),
        "limits": limits_json(false),
    }));
    assert!(bounded_len(&capped) <= MAX_RESPONSE_BYTES);
    assert_eq!(capped["state"], "too_large");
    assert_eq!(capped["limits"]["response_truncated"], true);
    assert!(capped["documents"].as_array().unwrap().is_empty());
    assert_eq!(capped["manifest"]["documents_omitted"], 1);
    assert_eq!(capped["manifest"]["entry_count"], 1);
    assert_eq!(capped["manifest"]["revision"], "a".repeat(40));
    assert_eq!(capped["snapshot"]["head_revision"], "a".repeat(40));
}

#[test]
fn lesson_renderer_caps_entries_and_total_text() {
    let memories = (0..20)
        .map(|index| memory::Memory {
            project: "cadence".to_string(),
            front: memory::Front {
                id: format!("lesson-{index}"),
                kind: "rule".to_string(),
                status: "accepted".to_string(),
                scope: memory::Scope::default(),
                source: None,
                confidence: "high".to_string(),
                created: "2026-01-01T00:00:00Z".to_string(),
                verified_at: Some("2026-01-01T00:00:00Z".to_string()),
                stale: None,
                supersedes: None,
                author: None,
                author_proof: None,
                contributors: Vec::new(),
                review_cycle: 0,
                active_operation: None,
                reviews: Vec::new(),
                finalizations: Vec::new(),
                policy: None,
            },
            path: PathBuf::from(format!("lesson-{index}.md")),
            body: format!(
                "{}\n\n**Why:** fixture\n\n**How to apply:** use it\n",
                "x".repeat(600)
            ),
        })
        .collect::<Vec<_>>();
    let (lessons, slugs) = memory::render_lessons(&memory::Matched {
        lessons: memories,
        withheld: Vec::new(),
        fresh: memory::Freshness::for_project(None),
    });
    assert!(slugs.len() <= memory::LESSON_MAX_ENTRIES);
    assert!(lessons.len() <= memory::LESSON_MAX_BYTES);
}

#[test]
fn blob_read_stays_on_pinned_head_after_repository_moves() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    assert!(git(&["config", "user.email", "context@test"])
        .status
        .success());
    assert!(git(&["config", "user.name", "context-test"])
        .status
        .success());
    std::fs::create_dir_all(repo.path().join("docs")).unwrap();
    std::fs::write(repo.path().join("docs/pinned.md"), "old head\n").unwrap();
    assert!(git(&["add", "-A"]).status.success());
    assert!(git(&["commit", "-qm", "old"]).status.success());
    let old_head = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    std::fs::write(repo.path().join("docs/pinned.md"), "new head\n").unwrap();
    assert!(git(&["add", "-A"]).status.success());
    assert!(git(&["commit", "-qm", "new"]).status.success());
    let pinned = read_blob(repo.path(), &old_head, "docs/pinned.md")
        .unwrap()
        .unwrap();
    assert_eq!(pinned, "old head\n");
}

/// CAD-2001: one checkout, two projects. Each reads its own tracked
/// manifest; the shared default serves only the project it names, and
/// a project the default does not name is refused, never given
/// another project's documents.
#[test]
fn a_shared_checkout_selects_each_projects_own_manifest() {
    let repo = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    assert!(git(&["config", "user.email", "context@test"])
        .status
        .success());
    assert!(git(&["config", "user.name", "context-test"])
        .status
        .success());
    let manifest = |project: &str, document: &str| {
        format!(
            "schema: 1\nproject: {project}\nagent_delivery: true\ndocuments:\n  \
             - id: scope\n    kind: scope\n    path: docs/{document}.md\n    \
             title: Scope\n    required: true\n"
        )
    };
    for (path, body) in [
        (
            DEFAULT_MANIFEST_PATH.to_string(),
            manifest("alpha", "alpha"),
        ),
        (
            "docs/cadence/projects/beta/project-context.yaml".to_string(),
            manifest("beta", "beta"),
        ),
        ("docs/alpha.md".to_string(), "ALPHA\n".to_string()),
        ("docs/beta.md".to_string(), "BETA\n".to_string()),
    ] {
        let full = repo.path().join(&path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, body).unwrap();
    }
    assert!(git(&["add", "-A"]).status.success());
    assert!(git(&["commit", "-qm", "contexts"]).status.success());
    let head = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_string();
    let fixture = |key: &str| project::Project {
        key: key.to_string(),
        name: None,
        goal: None,
        preset: None,
        client: None,
        target_date: None,
        financials_enabled: None,
        prefix: key[..3].to_uppercase(),
        repos: vec![project::Repo {
            path: Some(repo.path().to_string_lossy().to_string()),
            remote: None,
            base: None,
        }],
        components: Vec::new(),
        tags: Vec::new(),
        default_owner: None,
        build: None,
        memory: None,
        intake: None,
        id: None,
        policy: None,
        archived: false,
        archived_at: None,
        archived_by: None,
        archive_revision: 0,
        archive_changed_at: None,
        archive_changed_by: None,
    };
    let read = |key: &str| {
        let (path, text) = select_manifest(repo.path(), &head, key);
        let text = text.unwrap().expect("a manifest is tracked");
        let manifest: ContextManifest = serde_yaml::from_str(&text).unwrap();
        (path, manifest)
    };
    // beta's own manifest wins over the shared default.
    let (path, manifest) = read("beta");
    assert_eq!(path, "docs/cadence/projects/beta/project-context.yaml");
    assert_eq!(manifest.project, "beta");
    assert!(validate_manifest(&manifest, "beta").is_empty());
    // alpha has no per-project manifest: the default, which names it.
    let (path, manifest) = read("alpha");
    assert_eq!(path, DEFAULT_MANIFEST_PATH);
    assert!(validate_manifest(&manifest, "alpha").is_empty());
    // gamma is named by neither: the default is read but refused.
    let (path, manifest) = read("gamma");
    assert_eq!(path, DEFAULT_MANIFEST_PATH);
    assert!(!validate_manifest(&manifest, "gamma").is_empty());
    // pin follows the same selection, and refuses the mismatch.
    let pinned = pin(&fixture("beta"), None);
    assert_eq!(pinned.state, "ready");
    assert_eq!(pinned.documents[0].path, "docs/beta.md");
    let pinned = pin(&fixture("alpha"), None);
    assert_eq!(pinned.state, "ready");
    assert_eq!(pinned.documents[0].path, "docs/alpha.md");
    let pinned = pin(&fixture("gamma"), None);
    assert_eq!(pinned.state, "conflict");
    assert!(pinned.documents.is_empty());
    // A key is never trusted as a path component.
    assert!(project_manifest_path("../../etc").is_none());
    assert!(project_manifest_path("agents").is_some());
    assert_eq!(preferred_manifest_path("../x"), DEFAULT_MANIFEST_PATH);
}
