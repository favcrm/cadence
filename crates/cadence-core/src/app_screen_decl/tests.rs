use super::*;

const BODY: &str = "console.log(1);\n";

fn digest(bytes: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes.as_bytes()))
}

/// A genuine `app-screens/v1` declaration for exactly `body` as
/// `client.js`, with every digest computed from the same bytes.
fn declaration(app: &str, body: &str) -> String {
    serde_json::json!({
        "contract": "app-screens/v1",
        "app": app,
        "entry": "client.js",
        "assets": [{
            "name": "client.js",
            "media_type": "text/javascript",
            "sha256": digest(body),
            "size": body.len(),
        }],
        "provenance": {
            "source_digest": digest("source"),
            "sdk_digest": digest("sdk"),
            "toolchain_digest": digest("toolchain"),
        },
    })
    .to_string()
}

fn facts(body: &str) -> BTreeMap<String, ScreenAssetFact> {
    BTreeMap::from([(
        "client.js".to_string(),
        ScreenAssetFact {
            size: body.len() as u64,
            sha256: digest(body),
        },
    )])
}

/// One implementation, two callers: the bodies a native host holds and the
/// facts a hosted host reports reach the same verdict.
#[test]
fn facts_and_bodies_reach_the_same_verdict() {
    let manifest = declaration("demo", BODY);
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let from_bodies = validate_map(&manifest, &bodies).expect("bodies agree");
    let from_facts = validate_facts(&manifest, &facts(BODY)).expect("facts agree");
    assert_eq!(from_facts.app(), from_bodies.app());
    assert_eq!(from_facts.app(), "demo");
    assert_eq!(from_facts.asset_count(), 1);
    assert_eq!(from_facts.entry(), from_bodies.entry());
}

/// Every way the supplied facts can disagree with the declaration refuses:
/// a same-length body swap (digest only), a wrong size, a missing fact and
/// an undeclared fact.
#[test]
fn wrong_facts_are_refused() {
    let manifest = declaration("demo", BODY);
    let swapped = BODY.replace('1', "2");
    assert_eq!(swapped.len(), BODY.len());

    let mut tampered = facts(BODY);
    tampered.get_mut("client.js").unwrap().sha256 = digest(&swapped);
    assert!(validate_facts(&manifest, &tampered).is_err());

    let mut sized = facts(BODY);
    sized.get_mut("client.js").unwrap().size += 1;
    assert!(validate_facts(&manifest, &sized).is_err());

    assert!(validate_facts(&manifest, &BTreeMap::new()).is_err());

    let mut extra = facts(BODY);
    extra.insert(
        "styles.css".to_string(),
        ScreenAssetFact {
            size: 0,
            sha256: digest(""),
        },
    );
    assert!(validate_facts(&manifest, &extra).is_err());
}

/// Duplicate object keys refuse wherever they appear: a repeated top-level
/// field (serde's derived decode) and a repeated key inside the `tools`
/// map, which a plain map decode would otherwise collapse to the last
/// value. Each refusal is proved by behaviour, not by refusal wording: the
/// same declaration carrying the key once is admitted.
#[test]
fn a_repeated_key_anywhere_is_refused() {
    let manifest = declaration("demo", BODY);
    let repeated_field = manifest.replacen('{', "{\"app\":\"other\",", 1);
    assert!(validate_facts(&repeated_field, &facts(BODY)).is_err());

    let v2_with_tools = |tools: &str| {
        manifest
            .replacen("\"app-screens/v1\"", "\"app-screens/v2\"", 1)
            .replacen(
                '{',
                &format!("{{\"host_contract\":\"screen-media.v1\",\"tools\":{tools},"),
                1,
            )
    };
    let unique_alias = v2_with_tools("{\"media.read\":\"catalog\"}");
    assert!(
        validate_facts(&unique_alias, &facts(BODY)).is_ok(),
        "one alias is a valid declaration: {unique_alias}"
    );

    let repeated_alias = v2_with_tools("{\"media.read\":\"catalog\",\"media.read\":\"catalog\"}");
    assert!(
        validate_facts(&repeated_alias, &facts(BODY)).is_err(),
        "a shadowed tool alias must refuse: {repeated_alias}"
    );
}

/// The declaration grammar and bounds still decide before any digest is
/// compared: a declaration that breaks the closed grammar refuses from
/// bodies and from facts alike, while the valid one it was derived from is
/// admitted by both.
#[test]
fn declaration_rules_are_unchanged() {
    let manifest = declaration("demo", BODY);
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    assert!(validate_map(&manifest, &bodies).is_ok());
    assert!(validate_facts(&manifest, &facts(BODY)).is_ok());

    let broken = manifest.replacen("\"app\":\"demo\"", "\"app\":\"Demo\"", 1);
    assert!(validate_map(&broken, &bodies).is_err());
    assert!(validate_facts(&broken, &facts(BODY)).is_err());
}

/// A `screen-records.v1` declaration — the one contract that carries an
/// operations list — for exactly `body` as `client.js`.
fn records_declaration(body: &str, may: &[&str], operations: &[&str]) -> String {
    serde_json::json!({
        "contract": "app-screens/v2",
        "app": "demo",
        "entry": "client.js",
        "assets": [{
            "name": "client.js",
            "media_type": "text/javascript",
            "sha256": digest(body),
            "size": body.len(),
        }],
        "provenance": {
            "source_digest": digest("source"),
            "sdk_digest": digest("sdk"),
            "toolchain_digest": digest("toolchain"),
        },
        "host_contract": "screen-records.v1",
        "may": may,
        "operations": operations,
    })
    .to_string()
}

/// CAD-2263: `records.batch` and `records.aggregate` are native
/// vocabulary. A declaration listing them passes the strict admission
/// with only the `records.call` grant, because both are CALLs; a name
/// outside the closed set still refuses there.
#[test]
fn batch_and_aggregate_are_calls_and_an_unknown_verb_still_refuses() {
    let operations = ["records.batch", "records.aggregate"];
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &operations);
    let checked = validate_map(&call, &bodies).expect("both verbs decode and validate");
    assert_eq!(
        checked.operations(),
        &[
            ScreenOperation::RecordsBatch,
            ScreenOperation::RecordsAggregate
        ]
    );
    assert!(checked.operations().iter().all(|op| !op.is_slot()));
    assert_eq!(ScreenOperation::RecordsBatch.args_limit(), 49_152);
    assert_eq!(ScreenOperation::RecordsAggregate.args_limit(), 16_384);
    // CAD-2481: aggregate is a read-only-screen read; batch is a write.
    assert!(ScreenOperation::RecordsAggregate.is_screen_read());
    assert!(!ScreenOperation::RecordsBatch.is_screen_read());
    assert!(validate_facts(&call, &facts(BODY)).is_ok());

    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &operations);
    assert!(
        validate_map(&slot_only, &bodies).is_err(),
        "a CALL verb is not granted by the slot permission"
    );

    let unknown = records_declaration(BODY, &[MAY_RECORDS_CALL], &["records.truncate"]);
    assert!(validate_map(&unknown, &bodies).is_err());
    assert!(validate_facts(&unknown, &facts(BODY)).is_err());
}

#[test]
fn minutes_review_is_a_hosted_call_and_never_a_read_only_operation() {
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["minutes.review"]);
    let checked = validate_facts(&call, &facts(BODY)).expect("review is declared as a call");
    assert_eq!(checked.operations(), &[ScreenOperation::MinutesReview]);
    assert!(!ScreenOperation::MinutesReview.is_slot());
    assert!(!ScreenOperation::MinutesReview.is_screen_read());
    assert_eq!(ScreenOperation::MinutesReview.args_limit(), 49_152);
}

#[test]
fn hosted_records_merge_admits_a_write_call_but_not_a_slot() {
    let operations = ["records.merge"];
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &operations);
    let checked = validate_map(&call, &bodies).expect("hosted merge declaration is valid");
    let [operation] = checked.operations() else {
        panic!("expected exactly the declared merge operation");
    };
    assert!(!operation.is_slot());
    assert!(!operation.is_screen_read());
    assert!(validate_facts(&call, &facts(BODY)).is_ok());

    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &operations);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// CAD-2379: `calendar.query` is a read CALL. A declaration listing it
/// passes with `records.call` alone, a read-only screen may call it, and
/// it is not a SLOT; an unknown neighbour still refuses.
#[test]
fn calendar_query_is_a_read_call_and_an_unknown_verb_still_refuses() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["calendar.query"]);
    let checked = validate_map(&call, &bodies).expect("calendar.query validates");
    assert_eq!(checked.operations(), &[ScreenOperation::CalendarQuery]);
    assert!(ScreenOperation::CalendarQuery.is_screen_read());
    assert!(!ScreenOperation::CalendarQuery.is_slot());
    assert_eq!(ScreenOperation::CalendarQuery.args_limit(), 16_384);

    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["calendar.query"]);
    assert!(validate_map(&slot_only, &bodies).is_err());

    let unknown = records_declaration(BODY, &[MAY_RECORDS_CALL], &["calendar.update"]);
    assert!(validate_map(&unknown, &bodies).is_err());
}

/// CAD-2683: a read-only screen admits `works.query` and `works.get`;
/// every other Works operation (writes and the two slots) is refused.
#[test]
fn works_reads_are_screen_reads_and_every_works_write_and_slot_is_not() {
    assert!(ScreenOperation::WorksQuery.is_screen_read());
    assert!(ScreenOperation::WorksGet.is_screen_read());
    assert!(!ScreenOperation::WorksQuery.is_slot());
    assert!(!ScreenOperation::WorksGet.is_slot());
    for op in [
        ScreenOperation::WorksCreate,
        ScreenOperation::WorksPatch,
        ScreenOperation::WorksTrash,
        ScreenOperation::WorksRestore,
        ScreenOperation::WorksRequestReview,
        ScreenOperation::WorksReview,
        ScreenOperation::WorksExport,
    ] {
        assert!(
            !op.is_screen_read(),
            "{op:?} must stay refused on a read-only mount"
        );
    }
    assert!(ScreenOperation::WorksReview.is_slot());
    assert!(ScreenOperation::WorksExport.is_slot());
}

/// CAD-2402: `routines.list` is a CALL that parses with `records.call`
/// alone. It is not a SLOT and not a read-only-mount operation, so only an
/// operator session can call it.
#[test]
fn routines_list_is_an_operator_call_that_parses() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["routines.list"]);
    let checked = validate_map(&call, &bodies).expect("routines.list validates");
    assert_eq!(checked.operations(), &[ScreenOperation::RoutinesList]);
    assert!(!ScreenOperation::RoutinesList.is_slot());
    assert!(!ScreenOperation::RoutinesList.is_screen_read());
    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["routines.list"]);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// CAD-2706: `connections.assets` is an owner-only hosted CALL that parses
/// with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
#[test]
fn connections_assets_is_an_owner_call_that_parses() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.assets"]);
    let checked = validate_map(&call, &bodies).expect("connections.assets validates");
    assert_eq!(checked.operations(), &[ScreenOperation::ConnectionsAssets]);
    assert!(!ScreenOperation::ConnectionsAssets.is_slot());
    assert!(!ScreenOperation::ConnectionsAssets.is_screen_read());
    assert_eq!(ScreenOperation::ConnectionsAssets.args_limit(), 16_384);
    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.assets"]);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// CAD-2734: `connections.connect` is an owner-only hosted CALL that parses
/// with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
#[test]
fn connections_connect_is_an_owner_call_that_parses() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.connect"]);
    let checked = validate_map(&call, &bodies).expect("connections.connect validates");
    assert_eq!(checked.operations(), &[ScreenOperation::ConnectionsConnect]);
    assert!(!ScreenOperation::ConnectionsConnect.is_slot());
    assert!(!ScreenOperation::ConnectionsConnect.is_screen_read());
    assert_eq!(ScreenOperation::ConnectionsConnect.args_limit(), 16_384);
    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.connect"]);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// CAD-2751: `connections.ads.campaigns` is an owner-only hosted CALL that
/// parses with `records.call` alone; it is not a SLOT and not a read-only-mount verb.
#[test]
fn connections_ads_campaigns_is_an_owner_call_that_parses() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &["connections.ads.campaigns"]);
    let checked = validate_map(&call, &bodies).expect("connections.ads.campaigns validates");
    assert_eq!(
        checked.operations(),
        &[ScreenOperation::ConnectionsAdsCampaigns]
    );
    assert!(!ScreenOperation::ConnectionsAdsCampaigns.is_slot());
    assert!(!ScreenOperation::ConnectionsAdsCampaigns.is_screen_read());
    assert_eq!(
        ScreenOperation::ConnectionsAdsCampaigns.args_limit(),
        16_384
    );
    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["connections.ads.campaigns"]);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// CAD-3134 / AOS-926: External MCP bridge operations (`mcp.*`) parse under
/// `records.call`, never as SLOTs; reads allow `is_screen_read` while writes/connect stay owner-only.
#[test]
fn external_mcp_operations_validate_under_records_call() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let ops = [
        "mcp.connections.list",
        "mcp.connect",
        "mcp.call",
        "mcp.write",
    ];
    let call = records_declaration(BODY, &[MAY_RECORDS_CALL], &ops);
    let checked = validate_map(&call, &bodies).expect("mcp.* operations validate");
    assert_eq!(
        checked.operations(),
        &[
            ScreenOperation::McpConnectionsList,
            ScreenOperation::McpConnect,
            ScreenOperation::McpCall,
            ScreenOperation::McpWrite,
        ]
    );
    for op in checked.operations() {
        assert!(!op.is_slot());
    }
    assert!(ScreenOperation::McpConnectionsList.is_screen_read());
    assert!(ScreenOperation::McpCall.is_screen_read());
    assert!(!ScreenOperation::McpConnect.is_screen_read());
    assert!(!ScreenOperation::McpWrite.is_screen_read());
    assert_eq!(ScreenOperation::McpConnectionsList.args_limit(), 16_384);
    assert_eq!(ScreenOperation::McpConnect.args_limit(), 16_384);
    assert_eq!(ScreenOperation::McpCall.args_limit(), 16_384);
    assert_eq!(ScreenOperation::McpWrite.args_limit(), 49_152);
    let slot_only = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["mcp.connections.list"]);
    assert!(validate_map(&slot_only, &bodies).is_err());
}

/// The seam this operation exists for: a host-only operation passes the
/// host-owned asset-integrity admission while every native/strict
/// admission still refuses it. The admitted value is the narrow
/// [`AssetIntegrityChecked`] — the app tag and nothing else, so no
/// operation list can be read as verified — and it grants nothing.
#[test]
fn a_host_only_operation_passes_only_the_asset_integrity_admission() {
    let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
    let checked = validate_facts_asset_integrity(&manifest, &facts(BODY))
        .expect("a well-formed host operation token is admitted");
    assert_eq!(checked.app(), "demo");

    assert!(
        validate_facts(&manifest, &facts(BODY)).is_err(),
        "the strict fact admission still refuses an operation this core does not serve"
    );
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    assert!(
        validate_map(&manifest, &bodies).is_err(),
        "the native body admission still refuses it"
    );

    // The same declaration with a native operation passes both: the
    // host-owned admission decides the token bound only, never membership.
    let native = records_declaration(BODY, &[MAY_RECORDS_CALL], &["records.list"]);
    assert!(validate_facts_asset_integrity(&native, &facts(BODY)).is_ok());
    assert!(validate_facts(&native, &facts(BODY)).is_ok());

    // Deferring the CALL/SLOT grant to the caller does not widen the
    // `may` vocabulary or any other declaration rule.
    let ungranted_may = records_declaration(BODY, &["records.nope"], &["sends.cancel"]);
    assert!(validate_facts_asset_integrity(&ungranted_may, &facts(BODY)).is_err());
    let slot_on_actions = records_declaration(BODY, &[MAY_RECORDS_SLOT], &["sends.cancel"])
        .replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
    assert!(validate_facts_asset_integrity(&slot_on_actions, &facts(BODY)).is_err());
}

/// The host-owned admission compares bytes exactly as the strict one
/// does: a same-length body swap, a wrong size, a missing fact and an
/// undeclared fact all refuse.
#[test]
fn asset_integrity_still_compares_the_supplied_bytes_exactly() {
    let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
    assert!(validate_facts_asset_integrity(&manifest, &facts(BODY)).is_ok());

    let swapped = BODY.replace('1', "2");
    assert_eq!(swapped.len(), BODY.len());

    let mut tampered = facts(BODY);
    tampered.get_mut("client.js").unwrap().sha256 = digest(&swapped);
    assert!(validate_facts_asset_integrity(&manifest, &tampered).is_err());

    let mut sized = facts(BODY);
    sized.get_mut("client.js").unwrap().size += 1;
    assert!(validate_facts_asset_integrity(&manifest, &sized).is_err());

    assert!(validate_facts_asset_integrity(&manifest, &BTreeMap::new()).is_err());

    let mut extra = facts(BODY);
    extra.insert(
        "styles.css".to_string(),
        ScreenAssetFact {
            size: 0,
            sha256: digest(""),
        },
    );
    assert!(validate_facts_asset_integrity(&manifest, &extra).is_err());
}

/// Deferring the vocabulary does not weaken the shared parser:
/// malformed and duplicated declarations still refuse, operation tokens
/// stay typed, bounded and duplicate-free, and an unknown contract or
/// field still refuses.
#[test]
fn asset_integrity_still_refuses_malformed_and_duplicate_declarations() {
    let manifest = records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel"]);
    assert!(validate_facts_asset_integrity(&manifest, &facts(BODY)).is_ok());

    // A repeated operation entry, in the list and as a JSON field.
    let duplicate =
        records_declaration(BODY, &[MAY_RECORDS_CALL], &["sends.cancel", "sends.cancel"]);
    assert!(validate_facts_asset_integrity(&duplicate, &facts(BODY)).is_err());
    let repeated_field = manifest.replacen('{', "{\"app\":\"other\",", 1);
    assert!(validate_facts_asset_integrity(&repeated_field, &facts(BODY)).is_err());

    // The token bound stays enforced: non-empty, printable ASCII, at most
    // 64 bytes. The vocabulary grammar is the caller's, so a name like
    // `Sends.cancel` is a well-formed token here and the host's own
    // closed set is what refuses it.
    for bad in [
        "",
        "sends cancel",
        "sends\tcancel",
        "sends\ncancel",
        "sends.cancél",
    ] {
        let malformed = records_declaration(BODY, &[MAY_RECORDS_CALL], &[bad]);
        assert!(
            validate_facts_asset_integrity(&malformed, &facts(BODY)).is_err(),
            "operation {bad:?} must refuse"
        );
    }
    let too_long = "a".repeat(MAX_OPERATION_BYTES + 1);
    let malformed = records_declaration(BODY, &[MAY_RECORDS_CALL], &[too_long.as_str()]);
    assert!(validate_facts_asset_integrity(&malformed, &facts(BODY)).is_err());

    // A non-string member refuses through the typed decode.
    let non_string = manifest.replacen("\"sends.cancel\"", "1", 1);
    assert!(validate_facts_asset_integrity(&non_string, &facts(BODY)).is_err());

    // The operation count keeps its bound, at 64 accepted and 65 refused.
    {
        let names: Vec<String> = (0..MAX_OPERATIONS).map(|i| format!("sends.o{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let full = records_declaration(BODY, &[MAY_RECORDS_CALL], &refs);
        assert!(validate_facts_asset_integrity(&full, &facts(BODY)).is_ok());
    }
    {
        let mut names: Vec<String> = (0..MAX_OPERATIONS).map(|i| format!("sends.o{i}")).collect();
        names.push("sends.overflow".to_string());
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let oversized = records_declaration(BODY, &[MAY_RECORDS_CALL], &refs);
        assert!(validate_facts_asset_integrity(&oversized, &facts(BODY)).is_err());
    }

    // Operations still require the records host contract, the exact
    // provenance/digest grammar, and valid JSON.
    let actions = manifest.replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
    assert!(validate_facts_asset_integrity(&actions, &facts(BODY)).is_err());
    let v1 = manifest.replacen("\"app-screens/v2\"", "\"app-screens/v1\"", 1);
    assert!(validate_facts_asset_integrity(&v1, &facts(BODY)).is_err());
    let bad_digest = manifest.replacen(&digest(BODY), "sha256:short", 1);
    assert!(validate_facts_asset_integrity(&bad_digest, &facts(BODY)).is_err());
    assert!(validate_facts_asset_integrity("{", &facts(BODY)).is_err());
}

#[test]
fn navigation_section_i18n_validates_bounds_and_rejects_bad_inputs() {
    let base_manifest = |sections: &str| {
        format!(
            r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"section","default_section":"customers","sections":{sections}}}}}"#,
            BODY.len(),
            digest(BODY),
            digest("source"),
            digest("sdk"),
            digest("toolchain"),
        )
    };
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let nav = validate_map(
        &base_manifest(r#"[{"id":"customers","label":"Customers","i18n":{"zh-TW":{"label":"客戶"},"zh-HK":{"label":"客戶"}}}]"#),
        &bodies,
    )
    .unwrap()
    .navigation()
    .unwrap()
    .clone();
    assert_eq!(
        nav.sections[0].i18n.as_ref().unwrap()["zh-TW"].label,
        "客戶"
    );

    for bad_i18n in [
        "{}",
        r#"{"zh_TW":{"label":"客"}}"#,
        r#"{"zh-TW":{"label":"   "}}"#,
        r#"{"zh-TW":{"label":"客\n"}}"#,
        r#"{"zh-TW":{"label":"客\u2028"}}"#,
        r#"{"zh-tw":{"label":"客"},"zh-TW":{"label":"客"}}"#,
        r#"{"zh-TW":{"label":"客","extra":"x"}}"#,
        r#"{"zh-TW":{"label":"客"},"zh-TW":{"label":"客"}}"#,
    ] {
        let m = base_manifest(&format!(r#"[{{"id":"c","label":"C","i18n":{bad_i18n}}}]"#));
        assert!(validate_map(&m, &bodies).is_err(), "{bad_i18n}");
    }
    for bad_lbl in [r#""   ""#, r#""Bad\u2029Label""#] {
        assert!(
            validate_map(
                &base_manifest(&format!(r#"[{{"id":"c","label":{bad_lbl}}}]"#)),
                &bodies
            )
            .is_err()
        );
    }

    for reserved in ["ctx", "generation", "digest", "proof"] {
        let m = format!(
            r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"{reserved}","default_section":"customers","sections":[{{"id":"customers","label":"Customers"}}]}}}}"#,
            BODY.len(),
            digest(BODY),
            digest("source"),
            digest("sdk"),
            digest("toolchain"),
        );
        assert!(validate_map(&m, &bodies).is_err(), "{reserved}");
    }

    let many = (0..=MAX_I18N_LOCALES)
        .map(|i| format!(r#""en-x{i}":{{"label":"S"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    assert!(
        validate_map(
            &base_manifest(&format!(
                r#"[{{"id":"customers","label":"C","i18n":{{{many}}}}}]"#
            )),
            &bodies
        )
        .is_err()
    );
}
/// CAD-2555: a records-contract manifest with navigation sections
/// `customers` and `reports`, and `views` spliced in verbatim.
fn views_manifest(views: &str) -> String {
    format!(
        r#"{{"contract":"app-screens/v2","app":"crm","entry":"client.js","assets":[{{"name":"client.js","media_type":"text/javascript","size":{},"sha256":"{}"}}],"provenance":{{"source_digest":"{}","sdk_digest":"{}","toolchain_digest":"{}"}},"host_contract":"screen-records.v1","may":[],"navigation":{{"section_query":"section","default_section":"customers","sections":[{{"id":"customers","label":"Customers"}},{{"id":"reports","label":"Reports"}}]}},"views":{views}}}"#,
        BODY.len(),
        digest(BODY),
        digest("source"),
        digest("sdk"),
        digest("toolchain"),
    )
}

const PNL: &str = r#"{"id":"pnl","label":{"en":"Profit and loss","zh-TW":"損益表"},"section":"reports","record_id":"pnl","params":{"from":{"type":"date"},"to":{"type":"date"},"basis":{"type":"enum","values":["cash","accrual"],"required":true},"note":{"type":"string"}}}"#;

#[test]
fn views_are_parsed_with_their_labels_and_typed_params() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let checked = validate_map(&views_manifest(&format!("[{PNL}]")), &bodies).unwrap();
    let view = &checked.views().unwrap()[0];
    assert_eq!(view.id, "pnl");
    assert_eq!(view.label["zh-TW"], "損益表");
    assert_eq!(view.section, "reports");
    assert_eq!(view.record_id.as_deref(), Some("pnl"));
    assert_eq!(view.params["from"].kind, ScreenViewParamType::Date);
    assert_eq!(view.params["note"].kind, ScreenViewParamType::String);
    assert!(view.params["basis"].required);
    assert_eq!(
        view.params["basis"].values.as_deref(),
        Some(&["cash".to_string(), "accrual".to_string()][..])
    );
    assert!(!view.params["from"].required);
    assert!(view.params["basis"].labels.is_none());
    // A screen without `views` still validates and reports none.
    let bare = views_manifest("[]").replacen(r#","views":[]"#, "", 1);
    assert!(validate_map(&bare, &bodies).unwrap().views().is_none());
}

#[test]
fn enum_params_carry_optional_value_labels() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let view = r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"compare":{"type":"enum","values":["prior_year","none"],"labels":{"prior_year":{"en":"vs prior year","zh-TW":"對比去年"}}}}}"#;
    let checked = validate_map(&views_manifest(&format!("[{view}]")), &bodies).unwrap();
    let param = &checked.views().unwrap()[0].params["compare"];
    let labels = param.labels.as_ref().unwrap();
    assert_eq!(labels["prior_year"]["zh-TW"], "對比去年");
    // A value without a label is allowed, and the values are untouched.
    assert!(!labels.contains_key("none"));
    assert_eq!(param.values.as_ref().unwrap().len(), 2);
    // The bound is 40 UTF-16 units.
    let long = |n: usize| {
        let v = format!(
            r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":["x"],"labels":{{"x":{{"en":"{}"}}}}}}}}}}"#,
            "x".repeat(n)
        );
        validate_map(&views_manifest(&format!("[{v}]")), &bodies)
    };
    assert!(long(40).is_ok() && long(41).is_err());
    // Blank means only White_Space or U+FEFF (`trim` keeps U+FEFF); FEFF inside text is fine.
    let text = |t: &str| {
        let v = format!(
            r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":["x"],"labels":{{"x":{{"en":"{t}"}}}}}}}}}}"#
        );
        validate_map(&views_manifest(&format!("[{v}]")), &bodies)
    };
    assert!(text("\u{feff}").is_err() && text("\u{a0}\u{feff}\u{2003}").is_err());
    assert!(text("a\u{feff}b").is_ok());
}

#[test]
fn route_param_grammar_matches_the_card_and_the_route() {
    assert!(
        valid_view_param_name("as_at")
            && !valid_view_param_name("From")
            && !valid_view_param_name("")
    );
    assert!(!valid_view_param_name(&"a".repeat(25)) && valid_view_param_name(&"a".repeat(24)));
    assert!(valid_view_param_value("2026-07-01") && valid_view_param_value(&"x".repeat(200)));
    assert!(!valid_view_param_value("") && !valid_view_param_value(&"x".repeat(201)));
    assert!(!valid_view_param_value("a\u{7}b") && !valid_view_param_value("a\u{2028}b"));
}

#[test]
fn views_refuse_every_invalid_declaration() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let ok = |view: &str| validate_map(&views_manifest(&format!("[{view}]")), &bodies);
    assert!(ok(r#"{"id":"v","label":{"en":"V"},"section":"reports"}"#).is_ok());
    let too_many_params = (0..=MAX_VIEW_PARAMS)
        .map(|i| format!(r#""p{}":{{"type":"string"}}"#, "x".repeat(i + 1)))
        .collect::<Vec<_>>()
        .join(",");
    let bad = [
        r#"{"id":"V","label":{"en":"V"},"section":"reports"}"#, // id grammar
        r#"{"id":"","label":{"en":"V"},"section":"reports"}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"nope"}"#, // undeclared section
        r#"{"id":"v","label":{},"section":"reports"}"#,      // no label
        r#"{"id":"v","label":{"en":"  "},"section":"reports"}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","record_id":"Bad Id"}"#, // record id grammar
        r#"{"id":"v","label":{"en":"V"},"section":"reports","extra":1}"#,            // unknown key
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"From":{"type":"date"}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"number"}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date","values":["x"]}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum"}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":[]}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x","x"]}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date","extra":1}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"date"},"a":{"type":"date"}}}"#,
        // CAD-2710: option labels
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"y":{"en":"Y"}}}}}"#, // undeclared value
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{}}}}}"#, // empty locale map
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{}}}}"#, // empty labels
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"string","labels":{"x":{"en":"X"}}}}}"#, // not an enum
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X","en":"Y"}}}}}"#, // repeated locale
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X"},"x":{"en":"Y"}}}}}"#, // repeated value
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"zh_TW":"X"}}}}}"#, // bad locale tag
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":" "}}}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":{"en":"X\n"}}}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":{"x":"X"}}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"a":{"type":"enum","values":["x"],"labels":null}}}"#, // null labels
        r#"{"id":"v","label":{"en":"V","en":"W"},"section":"reports"}"#,
        // CAD-3142: view card duplicate keys
        r#"{"id":"v","label":{"en":"V"},"section":"reports","card":{"title":{"en":"A","en":"B"}}}"#,
        r#"{"id":"v","label":{"en":"V"},"section":"reports","params":{"mode":{"type":"enum","values":["a","b"]}},"card":{"actions":[{"run":"open_view","label":{"en":"Open"},"params":{"mode":"a","mode":"b"}}]}}"#,
    ];
    for view in bad {
        assert!(ok(view).is_err(), "{view}");
    }
    assert!(ok(&format!(r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{{too_many_params}}}}}"#)).is_err());
    let long_enum = (0..=20)
        .map(|i| format!(r#""v{i}""#))
        .collect::<Vec<_>>()
        .join(",");
    assert!(ok(&format!(r#"{{"id":"v","label":{{"en":"V"}},"section":"reports","params":{{"a":{{"type":"enum","values":[{long_enum}]}}}}}}"#)).is_err());
    // Whole-list rules: empty, duplicate ids, more than 20.
    assert!(validate_map(&views_manifest("[]"), &bodies).is_err());
    let one = r#"{"id":"v","label":{"en":"V"},"section":"reports"}"#;
    assert!(validate_map(&views_manifest(&format!("[{one},{one}]")), &bodies).is_err());
    let views = |count: usize| {
        let list = (0..count)
            .map(|i| format!(r#"{{"id":"v{i}","label":{{"en":"V"}},"section":"reports"}}"#))
            .collect::<Vec<_>>()
            .join(",");
        validate_map(&views_manifest(&format!("[{list}]")), &bodies)
    };
    assert!(views(MAX_VIEWS).is_ok());
    assert!(views(MAX_VIEWS + 1).is_err());
}

#[test]
fn views_need_the_records_contract_and_navigation() {
    let bodies = BTreeMap::from([("client.js".to_string(), BODY.to_string())]);
    let manifest = views_manifest(r#"[{"id":"v","label":{"en":"V"},"section":"reports"}]"#);
    let no_nav = manifest.replacen("\"navigation\"", "\"navigation_unused\"", 1);
    assert!(validate_map(&no_nav, &bodies).is_err());
    let v1_like = manifest.replacen("\"screen-records.v1\"", "\"screen-actions.v1\"", 1);
    assert!(validate_map(&v1_like, &bodies).is_err());
    assert!(validate_facts_asset_integrity(&v1_like, &BTreeMap::new()).is_err());
}
