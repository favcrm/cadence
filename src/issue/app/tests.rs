use super::*;

/// Manifest admission retains supplied requirements and refuses malformed ones.
#[test]
fn manifest_wires_requires() {
    let legacy = "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  connections: []\n---\n\nG\n";
    let m = parse_manifest(legacy).unwrap();
    assert!(!m.requires.declared(), "absent requires is legacy");

    let declared = "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  requires: {core: \">=0.0.0\", contracts: {app-chat: [1]}}\n---\n\nG\n";
    let m = parse_manifest(declared).unwrap();
    assert!(m.requires.declared());
    assert_eq!(m.requires.contracts["app-chat"], vec![1]);

    let malformed = "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  requires: {contracts: {app-chat: [0]}}\n---\n\nG\n";
    assert!(parse_manifest(malformed).is_err());
    let nonmap = "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  requires: ''\n---\n\nG\n";
    assert!(parse_manifest(nonmap).is_err());
    let bad_ver = "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  requires: {core: '>=1.0.0-alpha..1'}\n---\n\nG\n";
    assert!(parse_manifest(bad_ver).is_err());
    let bad_build =
        "---\napp: x\ntitle: t\nversion: '1'\nneeds:\n  requires: {core: '>=1.0.0+'}\n---\n\nG\n";
    assert!(parse_manifest(bad_build).is_err());
}

#[test]
fn cad692_publication_declaration_is_provider_neutral_and_bounded() {
    let good = "---\napp: studio\ntitle: Studio\nversion: '1'\nneeds:\n  capabilities:\n    publication: {schema: 1, capability: text.publish, version: 1, action: publish, resource_kind: connection_account, effect: send}\n---\nGuide\n";
    let manifest = parse_manifest(good).unwrap();
    assert_eq!(
        manifest.capabilities["publication"].capability,
        "text.publish"
    );
    assert!(manifest.connections.is_empty());
    for bad in [
        good.replace("effect: send", "effect: send, tool: publish_app_text"),
        good.replace("effect: send", "effect: send, provider: local"),
        good.replace("version: 1, action:", "version: 2, action:"),
        good.replace(
            "capabilities:",
            "connections: [publication]\n  capabilities:",
        ),
        good.replace("effect: send", "effect: draft"),
    ] {
        assert!(parse_manifest(&bad).is_err(), "{bad}");
    }
}

#[test]
fn cad632_read_and_draft_declarations_are_provider_neutral() {
    let app = "---\napp: studio\ntitle: Studio\nversion: '1'\nneeds:\n  capabilities:\n    source: {schema: 1, capability: social.read, version: 1, action: posts, resource_kind: connection_account, effect: read}\n    image: {schema: 1, capability: media.generate, version: 1, action: image, resource_kind: connection_account, effect: draft}\n---\nGuide\n";
    let parsed = parse_manifest(app).unwrap();
    assert_eq!(parsed.capabilities["source"].effect, "read");
    assert_eq!(parsed.capabilities["image"].effect, "draft");
    for bad in [
        app.replace("effect: read", "effect: send"),
        app.replace("social.read", "social.read;platform_call"),
        app.replace(
            "resource_kind: connection_account",
            "resource_kind: workspace",
        ),
    ] {
        assert!(parse_manifest(&bad).is_err(), "{bad}");
    }
}

const APP_MD: &str = "---\napp: content-studio\ntitle: Content studio\nversion: 0.1.0\n\
needs:\n  connections: [publish]\n---\n\n# Guide\n\nHow to run the studio.\n";

#[test]
fn manifest_parses_fields_and_slots() {
    let m = parse_manifest(APP_MD).unwrap();
    assert_eq!(m.app, "content-studio");
    assert_eq!(m.title, "Content studio");
    assert_eq!(m.version, "0.1.0");
    assert_eq!(m.connections, vec!["publish".to_string()]);
    assert_eq!(m.summary, None, "no summary is fine");
    assert!(m.guide.contains("Guide"));
}

/// CAD-563: `summary:` is the optional one-line purpose the board
/// shows — accepted and trimmed; a non-string or an oversize one
/// refuses like every other manifest field.
#[test]
fn manifest_summary_is_optional_wording() {
    let with = APP_MD.replace(
        "version: 0.1.0",
        "version: 0.1.0\nsummary:  Get a post written, checked and published.  ",
    );
    let m = parse_manifest(&with).unwrap();
    assert_eq!(
        m.summary.as_deref(),
        Some("Get a post written, checked and published.")
    );
    // A blank summary reads as none — a `summary:` line left empty
    // is not a refusal.
    let blank = APP_MD.replace("version: 0.1.0", "version: 0.1.0\nsummary: '  '");
    assert_eq!(parse_manifest(&blank).unwrap().summary, None);
    for bad in [
        APP_MD.replace("version: 0.1.0", "version: 0.1.0\nsummary: [a, b]"),
        APP_MD.replace(
            "version: 0.1.0",
            &format!("version: 0.1.0\nsummary: '{}'", "x".repeat(161)),
        ),
    ] {
        assert!(parse_manifest(&bad).is_err(), "{bad}");
    }
}

#[test]
fn manifest_refuses_gated_and_unknown_keys() {
    for bad in [
        "---\napp: x\ntitle: t\nversion: v\nrecords: {}\n---\n\nbody\n",
        "---\napp: x\ntitle: t\nversion: v\nbogus: 1\n---\n\nbody\n",
        "---\napp: x\ntitle: t\nversion: v\nneeds: {other: [a]}\n---\n\nbody\n",
    ] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
}

#[test]
fn manifest_requires_fields_and_good_names() {
    for bad in [
        "---\ntitle: t\nversion: v\n---\n\nbody\n",
        "---\napp: 'Bad Name'\ntitle: t\nversion: v\n---\n\nbody\n",
        "---\napp: x\ntitle: t\n---\n\nbody\n",
    ] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
}

/// Provider names alone cannot assign accounts or widen app grants.
/// Capability matching remains a separately reviewed resolver.
#[test]
fn provider_binding_names_do_not_derive_unreviewed_app_grants() {
    let pm = tempfile::tempdir().unwrap();
    let apps = pm.path().join("demo").join("apps");
    let dir = apps.join("capability-demo");
    std::fs::create_dir_all(dir.join("workflows")).unwrap();
    std::fs::write(
        dir.join("app.md"),
        "---\napp: capability-demo\ntitle: Social\nversion: 0.1.0\n\
needs:\n  connections: [publish]\n---\n\n# Guide\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("workflows").join("post.md"),
        "---\ntitle: Post\ngoal: Publish\ninputs:\n  publisher: { ask: Who }\n---\n\n\
## Publish\nagent: {{publisher}}\nuses: publish\n\nStage it.\n",
    )
    .unwrap();
    std::fs::write(
        apps.join("capability-demo.yaml"),
        "schema: 1\napp: capability-demo\ninstall_id: inst-1\n\
source:\n  kind: path\n  path: /tmp/src\n\
bindings:\n  publish: agenticos\n\
team:\n  publisher: pub-1\n\
installed_at: '2026-09-27T00:00:00Z'\ninstalled_by: operator\n",
    )
    .unwrap();
    let grants = derive_grants(pm.path(), "demo", "capability-demo").unwrap();
    assert!(
        grants.is_empty(),
        "provider names alone must never derive automatic grants"
    );

    let yaml = apps.join("capability-demo.yaml");
    let text = std::fs::read_to_string(&yaml)
        .unwrap()
        .replace("agenticos", "other");
    std::fs::write(&yaml, text).unwrap();
    let grants = derive_grants(pm.path(), "demo", "capability-demo").unwrap();
    assert!(grants.is_empty(), "{grants:?}");
}

/// CAD-864: `needs.views` declares the one descriptor contract a
/// bundle may carry; every other shape or value refuses, and the
/// gated `ui`/`schema` keys still refuse at top level.
#[test]
fn manifest_views_declaration_is_exact() {
    let base = "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  views:\n    contract: app-views/v1\n---\n\nGuide\n";
    let m = parse_manifest(base).unwrap();
    assert_eq!(m.view_contract.as_deref(), Some(app_view::CONTRACT));
    for bad in [
        // Unknown needs key still refuses.
        "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  viewz: {}\n---\n\nGuide\n",
        // Wrong contract tag.
        "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  views:\n    contract: app-views/v2\n---\n\nGuide\n",
        // views is not a bare scalar.
        "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  views: app-views/v1\n---\n\nGuide\n",
        // Extra keys under needs.views refuse.
        "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  views:\n    contract: app-views/v1\n    file: views/other.json\n---\n\nGuide\n",
        // Gated keys are still gated.
        "---\napp: demo\ntitle: Demo\nversion: '1'\nui: {}\n---\n\nGuide\n",
    ] {
        assert!(parse_manifest(bad).is_err(), "{bad}");
    }
    // No declaration → None.
    let none = parse_manifest(APP_MD).unwrap();
    assert_eq!(none.view_contract, None);
}

#[test]
fn manifest_display_i18n_merges_listing_and_top_level() {
    let mk = |extra: &str| {
        format!("---\napp: crm\ntitle: CRM\nversion: '0.2.2'\nsummary: Manage customers\nneeds:\n  connections: []\n{extra}\n---\n\nGuide\n")
    };
    let none = parse_manifest(APP_MD).unwrap();
    assert!(none.i18n.is_none() && none.display_i18n().is_null());

    let d = parse_manifest(&mk(
        "listing:\n  tagline: T\n  i18n: { zh-TW: { title: A, tagline: L, about: B }, zh-HK: { title: C } }\n\
         i18n: { zh-TW: { title: 客戶管理, summary: 管理 } }",
    ))
    .unwrap()
    .display_i18n();
    let z = &d["zh-TW"];
    assert_eq!(
        (
            z["title"].as_str(),
            z["summary"].as_str(),
            z["tagline"].as_str(),
            d["zh-HK"]["title"].as_str()
        ),
        (Some("客戶管理"), Some("管理"), Some("L"), Some("C"))
    );
    assert!(z.get("about").is_none());
    let locs = |a: u8, b: u8| {
        (a..b)
            .map(|i| format!("en-x{i}: {{ title: T }}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let ci = parse_manifest(&mk(&format!(
        "listing: {{ i18n: {{ zh-tw: {{ title: A, tagline: K }}, {} }} }}\ni18n: {{ zh-TW: {{ title: 客戶 }} }}",
        locs(0, 7)
    )))
    .unwrap()
    .display_i18n();
    let obj = ci.as_object().unwrap();
    assert!(obj.len() == 8 && obj.contains_key("zh-TW") && !obj.contains_key("zh-tw"));
    assert_eq!(
        (
            ci["zh-TW"]["title"].as_str(),
            ci["zh-TW"]["tagline"].as_str()
        ),
        (Some("客戶"), Some("K"))
    );
    assert!(parse_manifest(&mk(&format!(
        "listing: {{ i18n: {{ {} }} }}\ni18n: {{ {} }}",
        locs(0, 5),
        locs(5, 9)
    )))
    .is_err());
}

/// CAD-864: declaration and descriptor file pair up in the
/// validator — either alone refuses, a mismatched `app` refuses.
#[test]
fn descriptor_pairs_with_its_declaration() {
    let agents = HashSet::new();
    let descriptor = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("contracts/app-views/v1/examples/crm.json"),
    )
    .unwrap()
    .replace("\"app\": \"crm\"", "\"app\": \"demo\"");
    let manifest = "---\napp: demo\ntitle: Demo\nversion: '1'\nneeds:\n  views:\n    contract: app-views/v1\n---\n\nGuide\n";
    let workflow_md =
        "---\ntitle: Do\ngoal: g\n---\n\n## Step\nagent: a\n\nDo.\n\n### Acceptance\n- [ ] done\n";
    let files = vec![
        ("app.md".to_string(), manifest.to_string()),
        ("workflows/do.md".to_string(), workflow_md.to_string()),
        (app_view::REL_PATH.to_string(), descriptor.clone()),
    ];
    validate_texts(files.clone(), &agents, &[]).unwrap();
    // Declaration without the file refuses.
    let no_file: Vec<_> = files
        .iter()
        .filter(|(rel, _)| rel != app_view::REL_PATH)
        .cloned()
        .collect();
    assert!(validate_texts(no_file, &agents, &[]).is_err());
    // File without the declaration refuses.
    let no_decl = vec![
        ("app.md".to_string(), APP_MD.to_string()),
        ("workflows/do.md".to_string(), workflow_md.to_string()),
        (app_view::REL_PATH.to_string(), descriptor.clone()),
    ];
    assert!(validate_texts(no_decl, &agents, &[]).is_err());
    // Descriptor `app` must be the manifest's app.
    let other = descriptor.replace("\"app\": \"demo\"", "\"app\": \"other\"");
    let mismatched = vec![
        ("app.md".to_string(), manifest.to_string()),
        ("workflows/do.md".to_string(), workflow_md.to_string()),
        (app_view::REL_PATH.to_string(), other),
    ];
    assert!(validate_texts(mismatched, &agents, &[]).is_err());
    // Malformed descriptor refuses.
    let bad = vec![
        ("app.md".to_string(), manifest.to_string()),
        ("workflows/do.md".to_string(), workflow_md.to_string()),
        (app_view::REL_PATH.to_string(), "{}".to_string()),
    ];
    assert!(validate_texts(bad, &agents, &[]).is_err());
}

#[test]
fn split_ref_accepts_only_app_slash_workflow() {
    assert_eq!(split_ref("app/wf"), Some(("app", "wf")));
    assert_eq!(split_ref("wf"), None);
    assert_eq!(split_ref("a/b/c"), None);
    assert_eq!(split_ref("a/"), None);
    assert_eq!(split_ref("/b"), None);
    assert_eq!(split_ref("A/b"), None);
}
/// CAD-1177: a workflow-free app installs only when it is a genuine
/// standalone-tools plugin — an integrity-checked `app-screens/v2`
/// screen whose `tools` all resolve to declared read/draft
/// capability slots. An empty app, a failing-integrity screen, or a
/// tool naming an undeclared/send slot cannot substitute for
/// workflows and still refuses.
#[test]
fn cad1177_workflow_free_app_installs_only_with_a_real_v2_tools_screen() {
    let agents = HashSet::new();
    let js = "console.log('x')";
    let sha = |b: &str| format!("sha256:{:x}", Sha256::digest(b.as_bytes()));
    let manifest = "---\napp: studio\ntitle: Studio\nversion: '1'\nneeds:\n  capabilities:\n    source: {schema: 1, capability: social.read, version: 1, action: posts, resource_kind: connection_account, effect: read}\n---\nGuide\n";
    let screen = |tools: serde_json::Value| {
        serde_json::json!({
            "contract":"app-screens/v2","app":"studio","entry":"client.js",
            "host_contract":"screen-actions.v1","may":["tools.invoke"],
            "tools":tools,
            "assets":[{"name":"client.js","media_type":"text/javascript","sha256":sha(js),"size":js.len()}],
            "provenance":{"source_digest":sha("s"),"sdk_digest":sha("k"),"toolchain_digest":sha("t")}
        }).to_string()
    };
    let files = |decl: String| {
        vec![
            ("app.md".to_string(), manifest.to_string()),
            ("screens/composer/screens.json".to_string(), decl),
            ("screens/composer/client.js".to_string(), js.to_string()),
        ]
    };
    // A valid tools screen mapped to the declared `source` slot installs.
    validate_texts(
        files(screen(serde_json::json!({"instagram.read":"source"}))),
        &agents,
        &[],
    )
    .unwrap();
    // Empty app (no workflows, no qualifying screen) refuses.
    let empty = vec![("app.md".to_string(), manifest.to_string())];
    assert!(validate_texts(empty, &agents, &[]).is_err());
    // A v1 (read-only) screen is not a tools plugin.
    let mut v1: serde_json::Value =
        serde_json::from_str(&screen(serde_json::json!({"a.b":"source"}))).unwrap();
    v1["contract"] = serde_json::json!("app-screens/v1");
    v1.as_object_mut().unwrap().remove("tools");
    v1.as_object_mut().unwrap().remove("host_contract");
    v1["may"] = serde_json::json!([]);
    assert!(validate_texts(files(v1.to_string()), &agents, &[]).is_err());
    // A tool naming an undeclared slot refuses.
    assert!(validate_texts(
        files(screen(serde_json::json!({"a.b":"nosuchslot"}))),
        &agents,
        &[]
    )
    .is_err());
    // A tool resolving to a send-effect slot cannot stand alone.
    let send_manifest = manifest.replace("effect: read", "effect: send");
    let send_files = vec![
        ("app.md".to_string(), send_manifest),
        (
            "screens/composer/screens.json".to_string(),
            screen(serde_json::json!({"a.b":"source"})),
        ),
        ("screens/composer/client.js".to_string(), js.to_string()),
    ];
    assert!(validate_texts(send_files, &agents, &[]).is_err());
    // A broken-integrity screen (tampered client.js) refuses.
    let mut tampered = files(screen(serde_json::json!({"a.b":"source"})));
    tampered[2].1 = "tampered()".to_string();
    assert!(validate_texts(tampered, &agents, &[]).is_err());
}

/// CAD-1177: the `ig-tools-fixture` bundle ships NO `workflows/` —
/// it is the real on-disk tools-only app QA mounts and installs
/// against. This proves the shipped fixture validates (the
/// acceptance assertions about it belong to QA).
#[test]
fn cad1177_ig_tools_fixture_is_a_valid_workflow_free_app() {
    let agents = HashSet::new();
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/apps/ig-tools-fixture");
    let validated = validate(&dir, &agents, &[]).unwrap();
    assert_eq!(validated.manifest.app, "ig-tools-fixture");
    // No workflows members — the screen is the unit of work.
    assert!(validated
        .files
        .iter()
        .all(|(rel, _)| !rel.starts_with("workflows/")));
    // Its v2 screen integrity-checks and maps the alias to `source`.
    let map: BTreeMap<String, String> = validated.files.iter().cloned().collect();
    let pkg = crate::issue::app_screen_pkg::extract(&map, "feed").unwrap();
    assert_eq!(pkg.contract, "app-screens/v2");
    assert_eq!(pkg.tools["instagram.read"], "source");
}

/// CAD-1867: a bundle carrying one complete skill package, as the text map
/// install and run creation both validate. `declared` is the manifest's
/// `files`; `carried` is what the bundle actually holds.
fn skill_bundle(
    declared: &[&str],
    carried: &[(&str, &str)],
    workflow: &str,
) -> BTreeMap<String, String> {
    let manifest = serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": declared,
    });
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    files.insert(
        MANIFEST.to_string(),
        "---\napp: skill-app\ntitle: Skill app\nversion: '1'\nneeds:\n  \
         connections: []\n---\n\nGuide.\n"
            .to_string(),
    );
    files.insert("workflows/do.md".to_string(), workflow.to_string());
    files.insert(
        format!("{SKILL_DIR}/meeting-writer/{SKILL_MANIFEST}"),
        manifest.to_string(),
    );
    for (member, text) in carried {
        files.insert(
            format!("{SKILL_DIR}/meeting-writer/{member}"),
            text.to_string(),
        );
    }
    files
}

/// The storage guard workflow with a `skill:` line appended as the step's
/// last metadata line — the only position the plan parser can read.
fn skill_workflow(skill_line: &str) -> String {
    SKILL_BASE_WORKFLOW.replace(
        "agent: dev-1\nsize: S\n",
        &format!("agent: dev-1\nsize: S\n{skill_line}"),
    )
}

/// A minimal valid workflow the install gate accepts.
const SKILL_BASE_WORKFLOW: &str = "---\ntitle: \"Post: {{topic}}\"\ngoal: \"Publish {{topic}}\"\n\
inputs:\n  topic: { ask: \"About what?\" }\n---\n\n\
Why.\n\n## Research {{topic}}\nagent: dev-1\nsize: S\n\nDo it.\n\n### Acceptance\n- [ ] brief written\n";

fn skill_texts(files: &BTreeMap<String, String>) -> Vec<(String, String)> {
    files.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

fn install_error(files: &BTreeMap<String, String>) -> String {
    match validate_texts(skill_texts(files), &HashSet::new(), &[]) {
        Ok(_) => panic!("install accepts the bundle"),
        Err(error) => error.to_string(),
    }
}

const SKILL_MD: &str = "Read references/style.md, then run ./scripts/build.py.\n";
const STYLE_MD: &str = "Short sentences.\n";
const BUILD_PY: &str = "print('ok')\n";

/// The complete package installs and freezes every declared member
/// byte-exactly, with the manifest's own digest.
#[test]
fn cad1867_a_complete_skill_package_installs_and_freezes_its_bytes() {
    let files = skill_bundle(
        &[SKILL_ENTRY, "references/style.md", "scripts/build.py"],
        &[
            (SKILL_ENTRY, SKILL_MD),
            ("references/style.md", STYLE_MD),
            ("scripts/build.py", BUILD_PY),
        ],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let validated = validate_texts(skill_texts(&files), &HashSet::new(), &[]).unwrap();
    assert_eq!(validated.manifest.app, "skill-app");

    let package = skill_package(&files, "meeting-writer").unwrap();
    assert_eq!(package.name, "meeting-writer");
    assert_eq!(
        package
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        vec![SKILL_ENTRY, "references/style.md", "scripts/build.py"]
    );
    for file in &package.files {
        let exact = &files[&format!("{SKILL_DIR}/meeting-writer/{}", file.path)];
        assert_eq!(&file.text, exact, "{} froze different bytes", file.path);
        assert_eq!(
            file.sha256,
            format!("sha256:{}", sha256_hex(exact.as_bytes()))
        );
    }
    let manifest_path = format!("{SKILL_DIR}/meeting-writer/{SKILL_MANIFEST}");
    assert_eq!(
        package.manifest_sha256,
        format!("sha256:{}", sha256_hex(files[&manifest_path].as_bytes()))
    );
    assert!(package.digest.starts_with("sha256:"));
    // Deterministic: the same bytes freeze to the same package.
    assert_eq!(package, skill_package(&files, "meeting-writer").unwrap());
}

/// A manifest that omits a member its own declared text references is
/// refused at install, and the SAME validator refuses it again at run
/// creation — one function, so the two cannot disagree.
#[test]
fn cad1867_an_undeclared_reference_refuses_at_install_and_at_run_creation() {
    // SKILL.md names `references/style.md`; the manifest omits it and the
    // bundle does not carry it either, so only the reference scan catches
    // it.
    let files = skill_bundle(
        &[SKILL_ENTRY, "scripts/build.py"],
        &[(SKILL_ENTRY, SKILL_MD), ("scripts/build.py", BUILD_PY)],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let install = install_error(&files);
    assert!(install.contains("references/style.md"), "{install}");
    let run = skill_package(&files, "meeting-writer")
        .expect_err("run creation refuses")
        .to_string();
    assert!(run.contains("references/style.md"), "{run}");
}

/// The declared set must equal the present set in both directions, each
/// mismatch naming the path.
#[test]
fn cad1867_declared_and_present_sets_must_match() {
    // Present but undeclared.
    let extra = skill_bundle(
        &[SKILL_ENTRY, "scripts/build.py"],
        &[
            (SKILL_ENTRY, SKILL_MD),
            ("scripts/build.py", BUILD_PY),
            ("references/style.md", STYLE_MD),
        ],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let error = install_error(&extra);
    assert!(error.contains("references/style.md"), "{error}");
    assert!(error.contains("not declared"), "{error}");

    // Declared but absent.
    let missing = skill_bundle(
        &[SKILL_ENTRY, "notes.txt"],
        &[(SKILL_ENTRY, "See notes.txt.\n")],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let error = install_error(&missing);
    assert!(error.contains("notes.txt"), "{error}");
}

/// `SKILL.md` is required, `skill.json` is never one of its own members,
/// and an unknown field is refused by the closed decode.
#[test]
fn cad1867_the_manifest_is_closed_and_requires_its_entry() {
    let entry =
        |value: serde_json::Value| parse_skill_manifest(&value.to_string(), "meeting-writer");
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": ["scripts/a.py"],
    }))
    .unwrap_err()
    .to_string()
    .contains(SKILL_ENTRY));
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": [SKILL_ENTRY, SKILL_MANIFEST],
    }))
    .is_err());
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "other",
        "files": [SKILL_ENTRY],
    }))
    .is_err());
    assert!(entry(serde_json::json!({
        "schema": 2,
        "name": "meeting-writer",
        "files": [SKILL_ENTRY],
    }))
    .is_err());
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": [SKILL_ENTRY],
        "extra": 1,
    }))
    .is_err());
    // A nested directory is not a member.
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": [SKILL_ENTRY, "scripts"],
    }))
    .is_err());
    assert!(entry(serde_json::json!({
        "schema": 1,
        "name": "meeting-writer",
        "files": [SKILL_ENTRY, "scripts/a.rb"],
    }))
    .is_err());
}

/// The published caps: 16 declared members, 16 KiB per member, 4 KiB for
/// the manifest, 32 KiB per package.
#[test]
fn cad1867_the_skill_caps_are_enforced() {
    // 17 declared members.
    let mut declared: Vec<String> = vec![SKILL_ENTRY.to_string()];
    for n in 0..SKILL_FILES_MAX {
        declared.push(format!("references/r{n}.md"));
    }
    let names: Vec<&str> = declared.iter().map(String::as_str).collect();
    let mut carried: Vec<(&str, &str)> = vec![(SKILL_ENTRY, "Plain instructions.\n")];
    carried.extend(
        declared
            .iter()
            .skip(1)
            .map(|member| (member.as_str(), "x\n")),
    );
    let files = skill_bundle(&names, &carried, &skill_workflow("skill: meeting-writer\n"));
    assert!(
        install_error(&files).contains("at most"),
        "over the member count"
    );

    // One member over the per-file cap.
    let big = "a".repeat(SKILL_FILE_BYTES as usize + 1);
    let files = skill_bundle(
        &[SKILL_ENTRY, "notes.txt"],
        &[
            (SKILL_ENTRY, "See notes.txt.\n"),
            ("notes.txt", big.as_str()),
        ],
        &skill_workflow("skill: meeting-writer\n"),
    );
    assert!(skill_package(&files, "meeting-writer")
        .unwrap_err()
        .to_string()
        .contains("at most"));

    // Four 8 KiB members plus the manifest are over the package cap.
    let chunk = "b".repeat(8 * 1024);
    let files = skill_bundle(
        &[
            SKILL_ENTRY,
            "notes.txt",
            "references/a.md",
            "references/b.md",
            "references/c.md",
        ],
        &[
            (SKILL_ENTRY, "See notes.txt.\n"),
            ("notes.txt", chunk.as_str()),
            ("references/a.md", chunk.as_str()),
            ("references/b.md", chunk.as_str()),
            ("references/c.md", chunk.as_str()),
        ],
        &skill_workflow("skill: meeting-writer\n"),
    );
    assert!(skill_package(&files, "meeting-writer")
        .unwrap_err()
        .to_string()
        .contains("at most"));
}

/// A package may reference only its own declared members: another
/// package's path refuses, and so does a bare undeclared name.
#[test]
fn cad1867_a_reference_to_another_package_refuses() {
    let files = skill_bundle(
        &[SKILL_ENTRY],
        &[(SKILL_ENTRY, "See skills/other-skill/SKILL.md.\n")],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let error = install_error(&files);
    assert!(error.contains("other-skill"), "{error}");

    let bare = skill_bundle(
        &[SKILL_ENTRY],
        &[(SKILL_ENTRY, "See notes.md for the rules.\n")],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let error = install_error(&bare);
    assert!(error.contains("notes.md"), "{error}");
}

#[test]
fn cad1867_static_undeclared_material_cannot_disappear_from_the_scan() {
    let mut files: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::from([
        (
            "skills/demo/skill.json".into(),
            r#"{"schema":1,"name":"demo","files":["SKILL.md"]}"#.into(),
        ),
        ("skills/demo/SKILL.md".into(), "Read SKILL.md.\n".into()),
    ]);
    assert!(crate::issue::app::skill_package(&files, "demo").is_ok());
    let long_member = format!("scripts/{}.py", "a".repeat(246));
    for reference in [long_member, ".//scripts/missing.py".to_owned()] {
        files.insert("skills/demo/SKILL.md".into(), format!("Run {reference}.\n"));
        let error = crate::issue::app::skill_package(&files, "demo")
            .expect_err("static undeclared material must refuse")
            .to_string();
        assert!(error.contains("scripts/"), "{error}");
    }
}

/// Every `.`-led spelling of the same relative path is the same reference,
/// so a dotted form cannot hide material the plain form refuses.
#[test]
fn cad1867_dotted_spellings_are_not_a_way_around_the_scan() {
    let mut files: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::from([
        (
            "skills/demo/skill.json".into(),
            r#"{"schema":1,"name":"demo","files":["SKILL.md"]}"#.into(),
        ),
        ("skills/demo/SKILL.md".into(), "Read SKILL.md.\n".into()),
    ]);
    assert!(crate::issue::app::skill_package(&files, "demo").is_ok());
    for reference in [
        ".//./scripts/missing.py",
        ".//scripts/missing.py",
        "././scripts/missing.py",
        ".//./skills/other/SKILL.md",
        "../scripts/missing.py",
        "../references/spec.md",
    ] {
        files.insert("skills/demo/SKILL.md".into(), format!("Run {reference}.\n"));
        let error = crate::issue::app::skill_package(&files, "demo")
            .expect_err("a dotted spelling must still refuse")
            .to_string();
        assert!(
            error.contains("missing.py")
                || error.contains("other")
                || error.contains("through '..'"),
            "{reference}: {error}"
        );
    }
}

/// A workflow that names a package the bundle does not carry refuses at
/// install, and `skill:` must be the step's LAST metadata line.
#[test]
fn cad1867_a_declared_tag_must_resolve_and_be_the_last_metadata_line() {
    let files = skill_bundle(
        &[SKILL_ENTRY],
        &[(SKILL_ENTRY, "Plain instructions.\n")],
        &skill_workflow("skill: other-skill\n"),
    );
    let error = install_error(&files);
    assert!(error.contains("other-skill"), "{error}");

    let misordered = skill_workflow("skill: meeting-writer\nsize: S\n");
    let error = crate::issue::workflow::skill_tags(&misordered)
        .expect_err("skill must be last")
        .to_string();
    assert!(error.contains("last metadata line"), "{error}");
}

/// A frozen package is a value: updating the installed bundle afterwards
/// leaves the frozen material — and its digest — exactly as it was.
#[test]
fn cad1867_a_frozen_package_does_not_change_when_the_bundle_updates() {
    let mut files = skill_bundle(
        &[SKILL_ENTRY, "scripts/build.py"],
        &[
            (SKILL_ENTRY, "Run ./scripts/build.py.\n"),
            ("scripts/build.py", BUILD_PY),
        ],
        &skill_workflow("skill: meeting-writer\n"),
    );
    let frozen = skill_package(&files, "meeting-writer").unwrap();
    let frozen_json = serde_json::to_value(&frozen).unwrap();
    files.insert(
        format!("{SKILL_DIR}/meeting-writer/scripts/build.py"),
        "print('replaced')\n".to_string(),
    );
    let updated = skill_package(&files, "meeting-writer").unwrap();
    assert_ne!(frozen.digest, updated.digest);
    assert_eq!(serde_json::to_value(&frozen).unwrap(), frozen_json);
    assert_eq!(
        frozen.files[1].text, BUILD_PY,
        "the frozen value kept its own bytes"
    );
}

/// CAD-622: an installed copy stays immutable between approvals — an
/// edit to `<pm>/<project>/apps/<name>` moves the digest, the board's
/// approval word reads `changed` (the same predicate), and a run's
/// gate refuses `app_unapproved` instead of running unreviewed bytes.
#[test]
fn cad622_an_edit_after_approval_shows_changed_and_stops_runs() {
    let dir = tempfile::tempdir().unwrap();
    let pm = Pm::init(&dir.path().join("pm")).unwrap();
    crate::issue::write::project_add(&pm, "demo", "DEM", &[], &[], &[], None).unwrap();
    let base = pm.dir.join("demo").join(DIR).join("social-content");
    std::fs::create_dir_all(base.join("workflows")).unwrap();
    std::fs::write(
        base.join(MANIFEST),
        "---\napp: social-content\ntitle: Social content\nversion: '1'\nneeds:\n  connections: []\n---\n\nThe guide.\n",
    )
    .unwrap();
    std::fs::write(
        base.join("workflows").join("post.md"),
        "---\ntitle: \"Post\"\ngoal: \"Write one post\"\ninputs: {}\n---\n\n## Draft\n\nWrite it.\n\n### Acceptance\n- [ ] written\n",
    )
    .unwrap();
    std::fs::write(
        pm.dir.join("demo").join(DIR).join("social-content.yaml"),
        serde_yaml::to_string(&Record {
            schema: 1,
            app: "social-content".into(),
            install_id: "install-1".into(),
            source: Source::Path {
                path: "tests/fixtures/apps/social-content".into(),
            },
            bindings: Default::default(),
            team: Default::default(),
            installed_at: "2026-01-01T00:00:00Z".into(),
            installed_by: "operator".into(),
            updated_at: None,
            removed: None,
            restore_after: None,
            purge_after: None,
            catalogue: None,
        })
        .unwrap(),
    )
    .unwrap();
    let approved_digest = digest(&pm.dir, "demo", "social-content").unwrap();
    let payload = json!({
        "digest": approved_digest,
        "install_id": "install-1",
        "by": "operator",
        "revoked": false,
    });
    let mut approvals = std::collections::HashMap::new();
    approvals.insert(approval_key("demo", "social-content"), payload.clone());
    let rendered = plan_text(
        &pm.dir,
        &approvals,
        "demo",
        "social-content",
        "post",
        &BTreeMap::new(),
    )
    .expect("the approved install renders");
    assert!(rendered.contains("Write it"));

    // An edit to the installed copy — the bytes the operator approved
    // are no longer the bytes on disk.
    let guide = base.join(MANIFEST);
    let mut text = std::fs::read_to_string(&guide).unwrap();
    text.push_str("\nAn unapproved addition.\n");
    std::fs::write(&guide, text).unwrap();
    let moved = digest(&pm.dir, "demo", "social-content").unwrap();
    assert_ne!(moved, approved_digest, "the digest covers the guide");
    assert!(
        !approval_binds(&payload, &moved, "install-1"),
        "the board reads this install as changed, not approved"
    );
    let refused = plan_text(
        &pm.dir,
        &approvals,
        "demo",
        "social-content",
        "post",
        &BTreeMap::new(),
    )
    .expect_err("an edit after approval stops the run");
    assert!(
        refused
            .to_string()
            .contains("not approved for its current structure"),
        "{refused}"
    );
    // The operator's re-approval restores it.
    let mut approvals = approvals.clone();
    approvals.insert(
        approval_key("demo", "social-content"),
        json!({"digest": moved, "install_id": "install-1", "revoked": false}),
    );
    plan_text(
        &pm.dir,
        &approvals,
        "demo",
        "social-content",
        "post",
        &BTreeMap::new(),
    )
    .expect("re-approval admits the new bytes");
}
