#[test]
fn failed_rollback_guides_offline_restore_with_the_candidate_binary() {
    let mut host = Host::new(src(NEW, "behind", 71), 72);
    host.layout.releases = PathBuf::from("relative releases");
    let manifest = PathBuf::from("verified backup/pre update.json");
    let cwd = std::env::current_dir().unwrap();
    let backup = json!({"backup": {"schema_version": 71, "manifest": manifest}});
    let target_failure = Error::rejected("candidate health failed");

    assert_eq!(rollout::store_schema(&host.state).unwrap(), Some(72));
    let text =
        finish_auto_rollback_health(&host, NEW, OLD, &target_failure, &backup, Duration::ZERO)
            .unwrap_err()
            .to_string();

    assert!(text.contains("candidate health failed"), "{text}");
    assert!(text.contains(OLD), "{text}");
    assert!(text.contains("72") && text.contains("71"), "{text}");
    let lower = text.to_lowercase();
    let stop = lower.find("stop").expect("stop the daemon before recovery");
    let restore_step = lower.find("restore --force").expect("restore command");
    let separate = lower[restore_step..]
        .find("separate")
        .map(|index| index + restore_step)
        .expect("preserve a separate pre-restore backup");
    let start = lower[separate..]
        .find("start the previous")
        .map(|index| index + separate)
        .expect("start the previous binary after restoring");
    assert!(lower.contains("offline"), "{text}");
    assert!(
        lower[separate..start].contains("pre-restore backup"),
        "{text}"
    );
    assert!(
        stop < restore_step && restore_step < separate && separate < start,
        "{text}"
    );

    let command = text
        .split('`')
        .find(|part| part.contains("restore --force"))
        .expect("a copyable restore command");
    let candidate = cwd.join(host.layout.binary(NEW));
    assert!(
        command.contains(&format!("'{}'", candidate.display())),
        "{command}"
    );
    assert!(
        !command.contains(&host.layout.link.to_string_lossy().to_string()),
        "{command}"
    );
    assert!(
        command.contains(&format!("--state-dir '{}'", host.state.display())),
        "{command}"
    );
    assert!(
        command.contains(&format!("'{}'", cwd.join(&manifest).display())),
        "{command}"
    );
}

#[test]
fn failed_rollback_does_not_offer_a_restore_without_compatible_schema_proof() {
    let target_failure = Error::rejected("candidate health failed");
    for (store_schema, backup) in [
        (
            71,
            json!({"backup": {"schema_version": 71, "manifest": "/tmp/verified.json"}}),
        ),
        (72, json!({"backup": {"manifest": "/tmp/verified.json"}})),
        (
            72,
            json!({"backup": {"schema_version": 72, "manifest": "/tmp/verified.json"}}),
        ),
        (72, json!({"backup": {"schema_version": 71}})),
    ] {
        let host = Host::new(src(NEW, "behind", 71), store_schema);
        assert_eq!(
            rollout::store_schema(&host.state).unwrap(),
            Some(store_schema)
        );
        let text =
            finish_auto_rollback_health(&host, NEW, OLD, &target_failure, &backup, Duration::ZERO)
                .unwrap_err()
                .to_string();
        assert!(text.contains("candidate health failed"), "{text}");
        assert!(!text.contains("restore --force"), "{text}");
    }

    for previous_schema in [Some(70), None, Some(72)] {
        let mut source = src(NEW, "behind", 71);
        source.schema = previous_schema;
        let host = Host::new(source, 72);
        let backup = json!({"backup": {"schema_version": 71, "manifest": "/tmp/verified.json"}});
        let text =
            finish_auto_rollback_health(&host, NEW, OLD, &target_failure, &backup, Duration::ZERO)
                .unwrap_err()
                .to_string();
        assert!(!text.contains("restore --force"), "{text}");
        let lower = text.to_lowercase();
        assert!(
            lower.contains("compatib") && lower.contains("verif"),
            "{text}"
        );
    }
}
