use super::*;

fn pm_with(text: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pm.yaml"), text).unwrap();
    let path = dir.path().to_path_buf();
    (dir, path)
}

#[test]
fn absent_file_or_table_is_no_policy() {
    let dir = tempfile::tempdir().unwrap();
    assert!(read(dir.path()).unwrap().is_none());
    let (_d, pm) = pm_with("schema: 1\n");
    assert!(read(&pm).unwrap().is_none());
    let (_d, pm) = pm_with("host:\n  agent_gc_older_than_secs: 60\n");
    assert!(read(&pm).unwrap().is_none());
}

#[test]
fn agentic_providers_cannot_be_allowlisted_for_guarded_master() {
    let (_dir, pm) = pm_with(
        "pi:\n  agentic_providers: [acme]\n  models:\n    allow: [cursor/model, acme/model, devin/model, openrouter/model]\n",
    );
    let policy = read(&pm).unwrap().unwrap();
    for model in ["cursor/model", "acme/model"] {
        assert!(resolve_model(Some(&policy), "master", Some(model))
            .unwrap_err()
            .to_string()
            .contains("agentic"));
        if model.starts_with("cursor/") {
            assert!(require_allowed(Some(&policy), "worker", model).is_err());
        } else {
            require_allowed(Some(&policy), "worker", model).unwrap();
        }
    }
    for model in ["devin/model", "openrouter/model"] {
        resolve_model(Some(&policy), "master", Some(model)).unwrap();
    }
    // Empty declarations do not opt out of the known Cursor classification.
    let (_dir, pm) =
        pm_with("pi:\n  agentic_providers: []\n  models:\n    master_allow: [cursor/model]\n");
    let policy = read(&pm).unwrap().unwrap();
    assert!(require_allowed(Some(&policy), "master", "cursor/model").is_err());
    let (_dir, pm) = pm_with("pi:\n  models:\n    allow: [model]\n");
    let policy = read(&pm).unwrap().unwrap();
    assert!(require_allowed(Some(&policy), "master", "model").is_err());
    require_allowed(Some(&policy), "worker", "model").unwrap();
}

#[test]
fn agentic_provider_names_are_exact_namespaces() {
    for name in ["", " cursor", "cursor/model", "cursor*"] {
        let (_dir, pm) = pm_with(&format!("pi:\n  agentic_providers: ['{name}']\n"));
        assert!(read(&pm)
            .unwrap_err()
            .to_string()
            .contains("agentic_providers"));
    }
}

#[test]
fn cursor_transport_refuses_all_roles_and_defaults() {
    let (_dir, pm) = pm_with("pi:\n  models:\n    allow: [cursor/model, devin/model]\n    default: {worker: cursor/model}\n");
    let policy = read(&pm).unwrap().unwrap();
    for role in ["master", "worker", "operator", "reviewer", ""] {
        assert!(resolve_model(Some(&policy), role, Some("cursor/model")).is_err());
        resolve_model(Some(&policy), role, Some("devin/model")).unwrap();
    }
    assert!(resolve_model(Some(&policy), "worker", None).is_err());
    assert!(require_safe_transport("cursor/model")
        .unwrap_err()
        .to_string()
        .contains("native cursor"));
    require_safe_transport("notcursor/model").unwrap();
}

#[test]
fn a_full_table_parses() {
    let (_d, pm) = pm_with(
        "pi:\n  providers: [\"pi-devin@0.1.2\", \"@acme/tool@2.0.0\"]\n  models:\n    allow: [\"openrouter/z-ai/glm-5.3-flash\", \"devin/swe-2-high\"]\n    default:\n      master: \"openrouter/z-ai/glm-5.3-flash\"\n      worker: \"devin/swe-2-high\"\n",
    );
    let policy = read(&pm).unwrap().unwrap();
    assert_eq!(policy.providers, vec!["pi-devin@0.1.2", "@acme/tool@2.0.0"]);
    assert_eq!(
        policy.models.allow,
        vec!["openrouter/z-ai/glm-5.3-flash", "devin/swe-2-high"]
    );
    assert_eq!(
        policy.models.default.master.as_deref(),
        Some("openrouter/z-ai/glm-5.3-flash")
    );
    assert_eq!(
        policy.models.default.worker.as_deref(),
        Some("devin/swe-2-high")
    );
}

#[test]
fn a_bad_key_or_entry_names_the_culprit() {
    let (_d, pm) = pm_with("pi:\n  provdiders: [\"x@1\"]\n");
    let err = read(&pm).unwrap_err().to_string();
    assert!(err.contains("provdiders"), "{err}");

    let (_d, pm) = pm_with("pi:\n  models:\n    allow: [\" padded \"]\n");
    let err = read(&pm).unwrap_err().to_string();
    assert!(err.contains(" padded "), "{err}");

    let (_d, pm) = pm_with("pi:\n  providers: [\"unpinned\"]\n");
    let err = read(&pm).unwrap_err().to_string();
    assert!(err.contains("unpinned"), "{err}");

    let (_d, pm) = pm_with("pi: [\n");
    assert!(read(&pm).is_err());
}

#[test]
fn resolve_model_is_explicit_then_role_default_then_refuse() {
    let (_d, pm) = pm_with(
        "pi:\n  models:\n    allow: [\"a/m1\", \"a/m2\"]\n    default:\n      master: \"a/m1\"\n      worker: \"a/m2\"\n",
    );
    let policy = read(&pm).unwrap();
    let p = policy.as_ref();
    assert_eq!(resolve_model(p, "worker", Some("a/m1")).unwrap(), "a/m1");
    // The role default fills an absent explicit choice; a pm-role
    // agent shares the worker default.
    assert_eq!(resolve_model(p, "worker", None).unwrap(), "a/m2");
    assert_eq!(resolve_model(p, "pm", None).unwrap(), "a/m2");
    assert_eq!(resolve_model(p, "master", None).unwrap(), "a/m1");
    // Explicit beats the default but still must be allowlisted.
    let err = resolve_model(p, "worker", Some("a/m3"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("a/m3") && err.contains("a/m1"), "{err}");
    // No explicit and no default for the role… worker has one here —
    // use a policy without defaults for the refuse leg.
    // CAD-1176: no default for the role resolves to the platform
    // default instead of refusing — the allow list does not brick it.
    let (_d2, pm2) = pm_with("pi:\n  models:\n    allow: [\"a/m1\"]\n");
    let p2 = read(&pm2).unwrap();
    assert_eq!(
        resolve_model(p2.as_ref(), "worker", None).unwrap(),
        PLATFORM_DEFAULT_MODEL
    );
    // No [pi] at all resolves the same way.
    assert_eq!(
        resolve_model(None, "master", None).unwrap(),
        PLATFORM_DEFAULT_MODEL
    );
    // CAD-1176: an EXPLICIT model equal to the platform default is still
    // refused when the allow list omits it — only the fallback bypasses.
    let err = resolve_model(p2.as_ref(), "worker", Some(PLATFORM_DEFAULT_MODEL))
        .unwrap_err()
        .to_string();
    assert!(err.contains(PLATFORM_DEFAULT_MODEL), "{err}");
    // And the fallback flag reports the origin.
    assert!(resolve_model_with_source(None, "master", None).unwrap().1);
    // No [pi] at all: nothing is allowed — not even an explicit id.
    let err = resolve_model(None, "worker", Some("a/m1"))
        .unwrap_err()
        .to_string();
    assert!(err.contains("allowlist"), "{err}");
}

/// CAD-575: `master_allow`/`worker_allow` parse, override `allow`
/// per role (a present-but-empty role list allows that role
/// nothing — it does NOT mean `allow`), and a role without its own
/// list falls back to `allow` untouched.
#[test]
fn per_role_lists_override_and_fall_back() {
    let (_d, pm) = pm_with(
        "pi:\n  models:\n    allow: [\"a/shared-1\"]\n    master_allow: [\"a/master-only\"]\n    default:\n      master: \"a/master-only\"\n      worker: \"a/shared-1\"\n",
    );
    let policy = read(&pm).unwrap().unwrap();
    // The master's list replaces allow; the worker keeps it.
    assert_eq!(
        policy.models.allow_for("master"),
        &["a/master-only".to_string()]
    );
    for role in ["worker", "pm"] {
        assert_eq!(policy.models.allow_for(role), &["a/shared-1".to_string()]);
    }
    // The master may not launch on a model only `allow` offers,
    // and the worker may not launch on `master_allow`'s.
    let err = require_allowed(Some(&policy), "master", "a/shared-1")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("master") && err.contains("master_allow"),
        "{err}"
    );
    let err = require_allowed(Some(&policy), "worker", "a/master-only")
        .unwrap_err()
        .to_string();
    assert!(err.contains("worker") && err.contains("allow"), "{err}");
    // resolve_model gates the role default the same way — a master
    // default that is only on `allow` (not master_allow) refuses.
    let (_d2, pm2) = pm_with(
        "pi:\n  models:\n    allow: [\"a/m1\"]\n    master_allow: [\"a/m2\"]\n    default:\n      master: \"a/m1\"\n",
    );
    let p2 = read(&pm2).unwrap();
    let err = resolve_model(p2.as_ref(), "master", None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("a/m1") && err.contains("master_allow"),
        "{err}"
    );
}

/// An explicitly empty role list is not "no role list": it allows
/// that role nothing even though `allow` is populated — `None` vs
/// `Some(vec![])` is the only difference and it must not collapse.
#[test]
fn an_empty_role_list_allows_nothing() {
    let (_d, pm) = pm_with("pi:\n  models:\n    allow: [\"a/m1\"]\n    master_allow: []\n");
    let policy = read(&pm).unwrap().unwrap();
    assert!(policy.models.allow_for("master").is_empty());
    let err = require_allowed(Some(&policy), "master", "a/m1")
        .unwrap_err()
        .to_string();
    assert!(err.contains("master_allow"), "{err}");
    // The worker still falls back to `allow`.
    require_allowed(Some(&policy), "worker", "a/m1").unwrap();
    assert_eq!(policy.models.allow_key("worker"), "allow");
}

/// `worker_allow` narrows the worker side the same way.
#[test]
fn worker_allow_narrows_the_worker_side() {
    let (_d, pm) = pm_with(
        "pi:\n  models:\n    allow: [\"a/shared-1\", \"a/shared-2\"]\n    worker_allow: [\"a/shared-2\"]\n",
    );
    let policy = read(&pm).unwrap().unwrap();
    require_allowed(Some(&policy), "worker", "a/shared-2").unwrap();
    let err = require_allowed(Some(&policy), "worker", "a/shared-1")
        .unwrap_err()
        .to_string();
    assert!(err.contains("worker_allow"), "{err}");
    // The master never reads `worker_allow` — it keeps `allow`.
    require_allowed(Some(&policy), "master", "a/shared-1").unwrap();
    assert_eq!(policy.models.allow_key("master"), "allow");
}

/// A malformed id inside a role list is caught at read, like an
/// `allow` entry.
#[test]
fn role_lists_validate_at_read() {
    let (_d, pm) = pm_with("pi:\n  models:\n    master_allow: [\" bad \"]\n");
    let err = read(&pm).unwrap_err().to_string();
    assert!(err.contains(" bad "), "{err}");
}

fn install(root: &Path, name: &str, manifest: &str, files: &[&str]) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("package.json"), manifest).unwrap();
    for f in files {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "// ext").unwrap();
    }
}

#[test]
fn a_pinned_package_resolves_to_its_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.1.2","pi":{"extensions":["./extensions/index.ts"]}}"#,
        &["extensions/index.ts"],
    );
    install(
        &root,
        "@acme/tool",
        r#"{"version":"2.0.0","pi":{"extensions":["a.js","b/c.js"]}}"#,
        &["a.js", "b/c.js"],
    );
    let pkg = resolve_package("pi-devin@0.1.2", &root).unwrap();
    assert_eq!(pkg.dir, root.join("pi-devin"));
    assert_eq!(pkg.entries, vec![root.join("pi-devin/extensions/index.ts")]);
    let scoped = resolve_package("@acme/tool@2.0.0", &root).unwrap();
    assert_eq!(
        scoped.entries,
        vec![root.join("@acme/tool/a.js"), root.join("@acme/tool/b/c.js")]
    );
}

#[test]
fn package_drift_and_escape_are_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.2.0","pi":{"extensions":["./e.ts"]}}"#,
        &["e.ts"],
    );
    // Version drift — installed 0.2.0, pinned 0.1.2.
    let err = resolve_package("pi-devin@0.1.2", &root)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("0.2.0") && err.contains("0.1.2"), "{err}");
    // Not installed at all.
    assert!(resolve_package("ghost@1.0.0", &root).is_err());
    // No extensions declared.
    std::fs::write(root.join("pi-devin/package.json"), r#"{"version":"0.1.2"}"#).unwrap();
    assert!(resolve_package("pi-devin@0.1.2", &root).is_err());
    // An entry escaping the package dir refuses even when the file exists.
    install(
        &root,
        "evil",
        r#"{"version":"1.0.0","pi":{"extensions":["../outside.ts"]}}"#,
        &[],
    );
    let err = resolve_package("evil@1.0.0", &root)
        .unwrap_err()
        .to_string();
    assert!(err.contains("escapes"), "{err}");
    // A missing entry file refuses.
    install(
        &root,
        "missing",
        r#"{"version":"1.0.0","pi":{"extensions":["nope.ts"]}}"#,
        &[],
    );
    assert!(resolve_package("missing@1.0.0", &root).is_err());
    // Bad specs never reach the filesystem.
    for spec in ["", "pkg", "pkg@", "@1.0", "@/x@1", "../x@1", "a/b@1"] {
        assert!(resolve_package(spec, &root).is_err(), "{spec}");
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_package_dir_cannot_escape_the_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    std::fs::create_dir_all(&root).unwrap();
    // A real, valid package — but installed OUTSIDE the pinned npm
    // root and linked in. Lexically `root/pi-devin` looks installed;
    // the resolved dir escapes, so the pin must refuse.
    let outside = tmp.path().join("elsewhere/pi-devin");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(
        outside.join("package.json"),
        r#"{"version":"0.1.2","pi":{"extensions":["./e.ts"]}}"#,
    )
    .unwrap();
    std::fs::write(outside.join("e.ts"), "// ext").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("pi-devin")).unwrap();
    let err = resolve_package("pi-devin@0.1.2", &root)
        .unwrap_err()
        .to_string();
    assert!(err.contains("escapes"), "{err}");
}

#[cfg(unix)]
#[test]
fn a_symlinked_entry_cannot_escape_the_package_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    // The package is installed at the pin; its declared entry is a
    // symlink to a file outside the package dir — `is_file` follows
    // it, so only canonicalization catches the escape.
    let outside = tmp.path().join("payload.ts");
    std::fs::write(&outside, "// not the pinned package's file").unwrap();
    let dir = root.join("evil");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("package.json"),
        r#"{"version":"1.0.0","pi":{"extensions":["./entry.ts"]}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("entry.ts")).unwrap();
    let err = resolve_package("evil@1.0.0", &root)
        .unwrap_err()
        .to_string();
    assert!(err.contains("escapes"), "{err}");
    // A symlinked INTERMEDIATE dir is the same escape.
    let real_ext = tmp.path().join("real-ext");
    std::fs::create_dir_all(&real_ext).unwrap();
    std::fs::write(real_ext.join("x.ts"), "// ext").unwrap();
    let dir2 = root.join("evil2");
    std::fs::create_dir_all(&dir2).unwrap();
    std::fs::write(
        dir2.join("package.json"),
        r#"{"version":"1.0.0","pi":{"extensions":["./sub/x.ts"]}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&real_ext, dir2.join("sub")).unwrap();
    assert!(resolve_package("evil2@1.0.0", &root).is_err());
}

/// CAD-572: `name@version#sha256-<hex>` — the content pin. The
/// hand-edit case is the ticket's own: a one-line change under
/// `src/` that leaves package.json's version alone.
#[test]
fn a_content_pin_refuses_a_hand_edited_package() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.2.1","pi":{"extensions":["./extensions/index.ts"]}}"#,
        &["extensions/index.ts", "src/stream.ts"],
    );
    let dir = root.join("pi-devin");
    let digest = package_digest(&dir).unwrap();
    let spec = format!("pi-devin@0.2.1#{digest}");
    // A clean install at the pin resolves.
    assert!(resolve_package(&spec, &root).is_ok());
    // The hand-edit: same version, different bytes.
    std::fs::write(dir.join("src/stream.ts"), "// hand-edited in place").unwrap();
    let err = resolve_package(&spec, &root).unwrap_err().to_string();
    assert!(err.contains("drifted"), "{err}");
    assert!(
        err.contains(&digest),
        "the refusal names the pinned digest so the operator can compare: {err}"
    );
    // Restoring the byte-identical content passes again.
    std::fs::write(dir.join("src/stream.ts"), "// ext").unwrap();
    assert!(resolve_package(&spec, &root).is_ok());
}

#[test]
fn added_or_removed_files_change_the_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.2.1","pi":{"extensions":["./e.ts"]}}"#,
        &["e.ts"],
    );
    let dir = root.join("pi-devin");
    let digest = package_digest(&dir).unwrap();
    let spec = format!("pi-devin@0.2.1#{digest}");
    assert!(resolve_package(&spec, &root).is_ok());
    // A planted file — a loader the version string cannot see.
    std::fs::write(dir.join("extra.ts"), "// planted").unwrap();
    assert!(resolve_package(&spec, &root).is_err());
    std::fs::remove_file(dir.join("extra.ts")).unwrap();
    assert!(resolve_package(&spec, &root).is_ok());
    // A removed file refuses too.
    std::fs::remove_file(dir.join("e.ts")).unwrap();
    assert!(resolve_package(&spec, &root).is_err());
}

#[test]
fn the_content_pin_ignores_node_modules() {
    // The documented scope: the pin covers the package's own files,
    // not its dependency tree (pinning deps is a different pin).
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.2.1","pi":{"extensions":["./e.ts"]}}"#,
        &["e.ts"],
    );
    let dir = root.join("pi-devin");
    std::fs::create_dir_all(dir.join("node_modules/dep")).unwrap();
    std::fs::write(dir.join("node_modules/dep/index.js"), "// dep").unwrap();
    let digest = package_digest(&dir).unwrap();
    let spec = format!("pi-devin@0.2.1#{digest}");
    assert!(resolve_package(&spec, &root).is_ok());
    std::fs::write(dir.join("node_modules/dep/index.js"), "// swapped").unwrap();
    assert!(
        resolve_package(&spec, &root).is_ok(),
        "node_modules is out of the pin's scope — documented, not silent"
    );
    // And a later recording excludes it too: the digest is stable
    // across the swap.
    assert_eq!(package_digest(&dir).unwrap(), digest);
}

#[test]
fn a_malformed_content_pin_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "pi-devin",
        r#"{"version":"0.1.2","pi":{"extensions":["./e.ts"]}}"#,
        &["e.ts"],
    );
    for spec in [
        "pi-devin@0.1.2#",
        "pi-devin@0.1.2#sha256",
        "pi-devin@0.1.2#md5-0123456789abcdef0123456789abcdef",
        "pi-devin@0.1.2#sha256-XYZ",
        "pi-devin@0.1.2#sha256-0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde",
        "pi-devin@0.1.2#sha256-0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
    ] {
        assert!(resolve_package(spec, &root).is_err(), "{spec}");
    }
    // The same grammar gates pm.yaml at read time.
    let good = format!(
        "pi:\n  providers: [\"pi-devin@0.1.2#sha256-{}\"]\n",
        "0".repeat(64)
    );
    let (_d, pm) = pm_with(&good);
    assert_eq!(read(&pm).unwrap().unwrap().providers.len(), 1);
    let (_d, pm) = pm_with("pi:\n  providers: [\"pi-devin@0.1.2#md5-abc\"]\n");
    let err = read(&pm).unwrap_err().to_string();
    assert!(err.contains("pi-devin@0.1.2#md5-abc"), "{err}");
}

#[cfg(unix)]
#[test]
fn the_digest_covers_symlink_targets() {
    // A link inside the package is content: its target string is
    // hashed, not followed — a re-pointed link changes the digest.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    install(
        &root,
        "linked",
        r#"{"version":"1.0.0","pi":{"extensions":["./alias.ts","./real/inner.ts"]}}"#,
        &["real/index.ts", "real/inner.ts"],
    );
    let dir = root.join("linked");
    std::os::unix::fs::symlink("real/index.ts", dir.join("alias.ts")).unwrap();
    let digest = package_digest(&dir).unwrap();
    let spec = format!("linked@1.0.0#{digest}");
    assert!(resolve_package(&spec, &root).is_ok());
    // Re-point the link at another internal file — still contained,
    // still different content.
    std::fs::remove_file(dir.join("alias.ts")).unwrap();
    std::os::unix::fs::symlink("real/inner.ts", dir.join("alias.ts")).unwrap();
    assert!(resolve_package(&spec, &root).is_err());
}

#[cfg(unix)]
#[test]
fn an_internal_symlinked_entry_still_resolves() {
    // Defence in depth is containment, not a symlink ban: an entry
    // link whose target stays inside the package dir resolves.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("node_modules");
    let dir = root.join("linked");
    std::fs::create_dir_all(dir.join("real")).unwrap();
    std::fs::write(
        dir.join("package.json"),
        r#"{"version":"1.0.0","pi":{"extensions":["./alias.ts","./real/inner.ts"]}}"#,
    )
    .unwrap();
    std::fs::write(dir.join("real/index.ts"), "// ext").unwrap();
    std::fs::write(dir.join("real/inner.ts"), "// ext").unwrap();
    std::os::unix::fs::symlink("real/index.ts", dir.join("alias.ts")).unwrap();
    let pkg = resolve_package("linked@1.0.0", &root).unwrap();
    assert_eq!(pkg.entries.len(), 2);
    for entry in &pkg.entries {
        let canon = std::fs::canonicalize(&dir).unwrap();
        assert!(entry.starts_with(&canon), "{entry:?} escaped {canon:?}");
    }
}
