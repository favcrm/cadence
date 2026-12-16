use super::*;

const WORKFLOW: &str = "---\ntitle: \"Post: {{topic}}\"\ngoal: \"Publish {{topic}} for {{keyword}}\"\n\
inputs:\n  topic: { ask: \"About what?\" }\n  keyword: { ask: \"Phrase\", optional: true }\n---\n\n\
Why.\n\n## Research {{topic}}\nagent: dev-1\nsize: S\n\nDo it.\n\n### Acceptance\n- [ ] brief written\n\n\
## Write\nagent: dev-2\ndepends_on: 1\n\n### Acceptance\n- [ ] post done\n";
const MANIFEST_A: &str = "---\napp: fixture-app\ntitle: Fixture\nversion: '1'\nneeds:\n  connections: [cms]\n  capabilities:\n    publication: {schema: 1, capability: text.publish, version: 1, action: publish, resource_kind: connection_account, effect: send}\n---\n\nGuide.\n";
const MANIFEST_LISTING: &str = "---\napp: fixture-app\ntitle: Fixture\nversion: '1'\nneeds:\n  connections: []\nlisting:\n  tagline: Fixture app\n  category: other\n---\n\nGuide.\n";
const MANIFEST_B: &str = "---\napp: fixture-app\ntitle: Fixture\nversion: '2'\nneeds:\n  connections: []\n  capabilities:\n    publication: {schema: 1, capability: text.publish, version: 1, action: publish, resource_kind: connection_account, effect: send}\n    source: {schema: 1, capability: social.read, version: 1, action: list_posts, resource_kind: connection_account, effect: read}\n---\n\nGuide.\n";

fn bundle(dir: &std::path::Path, manifest: &str) {
    std::fs::create_dir_all(dir.join("workflows")).unwrap();
    std::fs::write(dir.join("app.md"), manifest).unwrap();
    std::fs::write(dir.join("workflows").join("do.md"), WORKFLOW).unwrap();
}

fn installed() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    tempfile::TempDir,
    String,
) {
    let pm_dir = tempfile::tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    // The tracker refuses its own tree as an installation source.
    let sources = tempfile::tempdir().unwrap();
    let pm = Pm::init(pm_dir.path()).unwrap();
    let source = sources.path().join("bundle-a");
    bundle(&source, MANIFEST_A);
    let out = install(
        &pm,
        state_dir.path(),
        source.to_str().unwrap(),
        None,
        &CatalogueClaim::Absent,
    )
    .unwrap();
    let id = out["install_id"].as_str().unwrap().to_string();
    (pm_dir, state_dir, sources, id)
}

/// The catalogue's publish script builds its entry from this block; it
/// must be the parsed manifest value, not a copy kept elsewhere.
#[test]
fn offline_check_reports_the_manifest_listing() {
    let dir = tempfile::tempdir().unwrap();
    bundle(dir.path(), MANIFEST_LISTING);
    let report = check_offline(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["listing"]["tagline"], "Fixture app");
    assert_eq!(report["listing"]["category"], "other");
}

#[test]
fn offline_check_reports_no_listing_as_null() {
    let dir = tempfile::tempdir().unwrap();
    bundle(dir.path(), MANIFEST_A);
    let report = check_offline(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    assert!(report["listing"].is_null(), "{report}");
}

/// CAD-1234: a hold over 1 s through `with_runtime_snapshot` reports the
/// caller's line, not a line inside this file; a same-process busy
/// refusal during the hold names the same site.
#[test]
fn a_long_hold_through_a_helper_names_the_outer_call_site() {
    let (pm_dir, _state, _sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    crate::issue::pmlock::HOLD_LINES.with(|l| l.borrow_mut().clear());
    let call_line = line!() + 1;
    with_runtime_snapshot(&pm, &id, |_, _| {
        let err = pm
            .lock_for(std::time::Duration::from_millis(200))
            .unwrap_err();
        assert_eq!(err.code(), Some("resource_busy"), "{err}");
        assert!(
            err.to_string().contains(&format!(
                "at=src/issue/app_catalog/workspace/tests.rs:{call_line}"
            )),
            "{err}"
        );
        std::thread::sleep(std::time::Duration::from_millis(1100));
        Ok(())
    })
    .unwrap();
    let lines = crate::issue::pmlock::HOLD_LINES.with(|l| l.borrow().clone());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].ends_with(&format!(
            "at=src/issue/app_catalog/workspace/tests.rs:{call_line}"
        )),
        "{}",
        lines[0]
    );
}

/// CAD-585: the show receipt exposes the declared slot contract —
/// typed capability slots plus untyped legacy slots — exactly as the
/// installed manifest declares them. Without the projection these
/// fields are absent and the board cannot match slots to reviewed
/// provider capabilities.
#[test]
fn show_exposes_declared_slot_capabilities_exactly() {
    let (pm_dir, _state, _sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    let shown = show(&pm, &id).unwrap();
    let publication = &shown["capabilities"]["publication"];
    assert_eq!(publication["capability"], "text.publish");
    assert_eq!(publication["version"], 1);
    assert_eq!(publication["action"], "publish");
    assert_eq!(publication["resource_kind"], "connection_account");
    assert_eq!(publication["effect"], "send");
    assert_eq!(shown["connection_slots"], json!(["cms"]));
}

/// The projection derives from the live bundle snapshot, never a
/// stored record: after an upgrade the receipt reflects the new
/// manifest, so a stale cached contract cannot survive a rebind.
#[test]
fn show_reflects_upgraded_manifest_capabilities() {
    let (pm_dir, _state, sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    let before = show(&pm, &id).unwrap();
    let source_b = sources.path().join("bundle-b");
    bundle(&source_b, MANIFEST_B);
    let digest = before["digest"].as_str().unwrap();
    let generation = before["catalog_generation"].as_str().unwrap();
    let check = upgrade_check(
        &pm,
        &id,
        source_b.to_str().unwrap(),
        digest,
        generation,
        &CatalogueClaim::Absent,
    )
    .unwrap();
    let new_digest = check["digest"].as_str().unwrap().to_string();
    upgrade(
        &pm,
        &UpgradeRequest {
            id: &id,
            source: source_b.to_str().unwrap(),
            expected_digest: digest,
            expected_generation: generation,
            expected_new_digest: &new_digest,
            request_id: "fixture-upgrade",
            catalogue: &CatalogueClaim::Absent,
            directory: CatalogueDirectory::Configured,
        },
        |_, _| Ok((json!({}), BTreeMap::new())),
        |_| Ok(Vec::new()),
    )
    .unwrap();
    let after = show(&pm, &id).unwrap();
    assert_eq!(after["capabilities"]["source"]["capability"], "social.read");
    assert_eq!(after["capabilities"]["source"]["effect"], "read");
    assert_eq!(after["connection_slots"], json!([]));
}

/// Forged or unknown installation IDs never describe a bundle —
/// the exact-ID parse refuses path traversal and the lookup
/// refuses anything that is not a live installation.
#[test]
fn show_refuses_forged_and_unknown_installation_ids() {
    let (pm_dir, _state, _sources, _id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    for forged in ["", "install-a", "../catalog", "a/b", "not-a-uuid"] {
        assert!(show(&pm, forged).is_err(), "admitted {forged}");
    }
    assert!(show(&pm, "0123456789abcdef0123456789abcdef").is_err());
}

/// CAD-1189: reads and runtime admission answer while another handle
/// holds the PM write lock. Before, each waited out the 15 s lock
/// deadline and failed `resource_busy`.
#[test]
fn reads_and_admission_do_not_wait_for_the_pm_lock() {
    let (pm_dir, _state, _sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    let _held = pm.lock().unwrap();
    let other = Pm::at(pm_dir.path()).unwrap();
    assert!(other.try_lock().unwrap().is_none(), "lock is really held");
    let started = std::time::Instant::now();
    assert_eq!(list(&other).unwrap().as_array().unwrap().len(), 1);
    let shown = show(&other, &id).unwrap();
    let digest = shown["digest"].as_str().unwrap().to_string();
    let seen = with_runtime_read(&other, &id, |row, _| Ok(row["digest"].clone())).unwrap();
    assert_eq!(seen, json!(digest));
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

/// CAD-1212: the seam fires between `describe` and the bundle
/// `snapshot`; a bundle edit there trips the digest compare, so the
/// read ends `busy` after its retries and the callback never runs.
#[test]
fn runtime_read_refuses_a_bundle_edited_after_describe() {
    let (pm_dir, _state, _sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    let app_md = pm_dir.path().join(".apps").join(&id).join("app.md");
    let app_md = if app_md.exists() {
        app_md
    } else {
        walk_find(pm_dir.path(), "app.md").expect("installed app.md")
    };
    let hits = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = hits.clone();
    read_seam::set_hook(Some(Box::new(move || {
        seen.set(seen.get() + 1);
        let mut text = std::fs::read_to_string(&app_md).unwrap();
        text.push_str(&format!("\nedit {}\n", seen.get()));
        std::fs::write(&app_md, text).unwrap();
    })));
    let ran = std::cell::Cell::new(false);
    let err = with_runtime_read(&pm, &id, |_, _| {
        ran.set(true);
        Ok(())
    })
    .unwrap_err();
    read_seam::set_hook(None);
    assert_eq!(err.code(), Some("resource_busy"), "{err:?}");
    assert!(err.to_string().contains("runtime admission"), "{err}");
    assert_eq!(hits.get(), READ_ATTEMPTS, "one hook call per attempt");
    assert!(!ran.get(), "callback ran on a torn read");
}

fn walk_find(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == ".git") {
                continue;
            }
            if let Some(found) = walk_find(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

/// CAD-1212: the retry classifier matches codes, not message text.
#[test]
fn retry_classifier_matches_codes_not_text() {
    let reworded = Error::invalid(super::super::PENDING_UPGRADE, "totally different words");
    assert!(is_pending(&reworded));
    assert!(!is_pending(&Error::rejected(
        "workspace upgrade is pending; use app catalog upgrade-recover"
    )));
    let changed = Error::invalid(super::super::ADMISSION_CHANGED, "reworded");
    assert!(changed_underneath(&changed));
    assert!(!changed_underneath(&Error::rejected(
        "installation changed during runtime admission"
    )));
}

/// A crashed leftover journal (no live writer) keeps the recovery
/// refusal; it is never reported as retryable `busy`.
#[test]
fn leftover_pending_journal_is_not_busy() {
    let (pm_dir, _state, _sources, id) = installed();
    let pm = Pm::at(pm_dir.path()).unwrap();
    std::fs::write(pm_dir.path().join(UPGRADE_PENDING), "x: 1\n").unwrap();
    for err in [list(&pm).unwrap_err(), show(&pm, &id).unwrap_err()] {
        assert_eq!(err.kind(), "rejected", "{err:?}");
    }
}

/// CAD-1202: an entry with `Storage::Legacy` answers `list`, `show`
/// and `with_runtime_read` while another handle holds the PM lock. A
/// crash leftover (odd counter, no live writer) still answers, through
/// the locked path; a live writer mid-rewrite is retryable `busy`.
#[test]
fn legacy_entries_answer_without_the_pm_lock() {
    let pm_dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let sources = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    let pm = Pm::init(pm_dir.path()).unwrap();
    crate::issue::write::project_add(
        &pm,
        "legacy",
        "LEG",
        &[repo.path().display().to_string()],
        &[],
        &[],
        None,
    )
    .unwrap();
    let src = sources.path().join("fixture-app");
    bundle(&src, MANIFEST_A);
    crate::issue::app::install(&pm, "legacy", src.to_str().unwrap(), state.path(), "t").unwrap();
    crate::issue::app_catalog::migrate_authorized(&pm).unwrap();
    let rows = list(&pm).unwrap();
    let row = &rows.as_array().unwrap()[0];
    assert_eq!(row["storage_kind"], "legacy", "{row}");
    let id = row["install_id"].as_str().unwrap().to_string();

    let gen_file = pm_dir.path().join(".git/cadence-legacy-generation");
    let held = pm.lock().unwrap();
    let other = Pm::at(pm_dir.path()).unwrap();
    assert!(other.try_lock().unwrap().is_none(), "lock is really held");
    let started = std::time::Instant::now();
    assert_eq!(list(&other).unwrap().as_array().unwrap().len(), 1);
    assert_eq!(show(&other, &id).unwrap()["storage_kind"], "legacy");
    with_runtime_read(&other, &id, |row, _| Ok(row["digest"].clone())).unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(5));

    // Odd while a live writer holds the lock: retryable busy.
    std::fs::write(&gen_file, "7").unwrap();
    let err = list(&other).unwrap_err();
    assert_eq!(err.kind(), "busy", "{err:?}");
    drop(held);
    // Odd with no live writer: a crash leftover, read under the lock.
    assert_eq!(list(&other).unwrap().as_array().unwrap().len(), 1);
}

#[test]
fn describe_id_projects_navigation_and_i18n_without_changing_generation() {
    let td = || tempfile::tempdir().unwrap();
    let (pm_dir, state_dir, sources) = (td(), td(), td());
    let (pm, src) = (Pm::init(pm_dir.path()).unwrap(), sources.path().join("crm"));
    bundle(&src, "---\napp: crm\ntitle: CRM\nversion: '0.2.2'\nsummary: Manage\nneeds: {connections: [], requires: {contracts: {app-screens: [1], screen-records: [1]}}}\nlisting: {tagline: Track., i18n: {zh-TW: {tagline: 輕鬆}}}\ni18n: {zh-TW: {title: 客戶管理}}\n---\n\nGuide.\n");
    let js = "console.log(1);\n";
    let sha = {
        use sha2::{Digest, Sha256};
        format!("sha256:{:x}", Sha256::digest(js.as_bytes()))
    };
    let screen = serde_json::json!({
        "contract": "app-screens/v2", "app": "crm", "entry": "client.js",
        "assets": [{"name": "client.js", "media_type": "text/javascript", "sha256": sha, "size": js.len()}],
        "provenance": {"source_digest": format!("sha256:{}", "a".repeat(64)), "sdk_digest": format!("sha256:{}", "b".repeat(64)), "toolchain_digest": format!("sha256:{}", "c".repeat(64))},
        "host_contract": "screen-records.v1", "may": [],
        "navigation": {"section_query": "section", "default_section": "c", "sections": [{"id": "c", "label": "Customers", "i18n": {"zh-TW": {"label": "客戶"}}}]}
    });
    let mut screen = screen;
    screen["views"] = serde_json::json!([{"id":"pnl","label":{"en":"P"},"section":"c"}]);
    std::fs::create_dir_all(src.join("screens/main")).unwrap();
    std::fs::write(src.join("screens/main/client.js"), js).unwrap();
    std::fs::write(src.join("screens/main/screens.json"), screen.to_string()).unwrap();
    let out = install(
        &pm,
        state_dir.path(),
        src.to_str().unwrap(),
        None,
        &CatalogueClaim::Absent,
    )
    .unwrap();
    let catalog = Catalog::load(&pm.dir).unwrap();
    let desc = describe_id(
        &pm,
        &catalog,
        &InstallationId::parse(out["install_id"].as_str().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(desc["catalog_generation"], hash(&yaml(&catalog).unwrap()));
    assert_eq!(
        (
            &desc["i18n"]["zh-TW"]["title"],
            &desc["i18n"]["zh-TW"]["tagline"],
            &desc["navigation"]["sections"][0]["i18n"]["zh-TW"]["label"]
        ),
        (&json!("客戶管理"), &json!("輕鬆"), &json!("客戶"))
    );
    // CAD-2710: only the single-installation read carries the declared views.
    assert!(desc.get("views").is_none());
    assert!(list(&pm).unwrap()[0].get("views").is_none());
    let shown = show(&pm, out["install_id"].as_str().unwrap()).unwrap();
    assert_eq!(shown["views"][0]["id"], "pnl");
    assert_eq!(shown["navigation"], desc["navigation"]);
}
