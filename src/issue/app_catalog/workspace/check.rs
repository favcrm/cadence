use super::*;

/// Read-only install proposal (CAD-1186). Resolves and validates exactly as
/// `install` does and returns the digest `--expected-digest` must carry. It
/// writes nothing: no catalog, journal or lock file is created.
///
/// CAD-1422: `builtin:<catalog_id>` was the host built-in source form; the
/// catalog is retired, so a `builtin:` source is refused here.
#[doc(hidden)]
pub fn install_check(pm: &Pm, source: &str, catalogue: &CatalogueClaim) -> Result<Value> {
    install_check_from(pm, source, catalogue, CatalogueDirectory::Configured)
}

pub(in crate::issue::app_catalog) fn install_check_from(
    pm: &Pm,
    source: &str,
    catalogue: &CatalogueClaim,
    directory: CatalogueDirectory<'_>,
) -> Result<Value> {
    let (files, validated, provenance) = match source.strip_prefix(BUILTIN_SOURCE_PREFIX) {
        Some(catalog_id) => builtin_bundle(pm, catalog_id)?,
        None => resolved_bundle(pm, source)?,
    };
    optimistic(pm, || {
        let root = Root::open(&pm.dir)?;
        let (catalog, _) = current(&root)?;
        same_name_workspace(&catalog, &validated.manifest.app)
    })?;
    let digest = bundle_digest(&files);
    let decision = catalogue_decision(
        None,
        catalogue,
        false,
        None,
        &validated.manifest,
        &digest,
        directory,
    )?;
    Ok(json!({"schema":1,"name":validated.manifest.app,
        "version":validated.manifest.version,"source":provenance,
        "catalogue":decision.origin,"digest":digest,
        "files":files.keys().collect::<Vec<_>>(),
        "access_diff":declared_access_changes(None, &validated.manifest),
        "committed":false,"compatibility":validated.compatibility,"notes":validated.notes,
        "secret_warnings":crate::secret::warnings_json(&validated.secret_warnings)}))
}

/// CAD-1270: stable refusal codes `cadence app check` reports. The code
/// names the stage that refused — transport, source, inventory or
/// content — and is what a caller matches on; the validator's message
/// stays the detail. A refusal report is byte-stable for the same
/// bytes: the code never depends on order, paths or wording.
pub(super) const CHECK_TRANSPORT: &str = "app_check_transport";
pub(super) const CHECK_SOURCE: &str = "app_check_source";
pub(super) const CHECK_INVENTORY: &str = "app_check_inventory";
pub(super) const CHECK_CONTENT: &str = "app_check_content";

pub(super) fn check_refusal(mut report: Value, code: &str, error: &Error) -> Value {
    report["ok"] = json!(false);
    report["refusal"] = json!({
        "code": code,
        "kind": error.kind(),
        "message": error.to_string(),
    });
    report
}

/// The host block of the check report — this build's own core version
/// and contract registry, so a refusal can be read against the host it
/// ran on. `compat::host` is the same descriptor `requires` checks
/// against; there is no invented compatibility matrix.
pub(super) fn check_host_block() -> Result<Value> {
    let host = app_compat::host(env!("CARGO_PKG_VERSION"))?;
    Ok(json!({
        "core": host.core.to_string(),
        "contracts": host
            .supported
            .iter()
            .map(|(name, majors, _)| (*name, *majors))
            .collect::<BTreeMap<_, _>>(),
    }))
}

/// CAD-1270 `cadence app check <dir>`: the bundle's offline
/// byte-validation report — the identical `snapshot` + `validate_texts`
/// pipeline `install_check` runs (entry grammar, per-file and aggregate
/// caps, manifest, descriptors, workflow checks, `requires` against this
/// build's contracts, the secret guard) and the same `bundle_digest`,
/// computed with no daemon, no store, no PM read or write and no
/// transport.
///
/// Sources: a local directory (relative paths are canonicalized).
/// `builtin:<catalog id>` is the retired catalog form (CAD-1422) — the
/// host ships no embedded bundles, so it is refused at the source stage
/// like an unknown source. A git/URL source is refused: it is a
/// transport, not bytes in hand, and the daemon vets remote sources.
///
/// Stateful admission is deliberately not reproduced — the report's
/// `stateful_admission` field says so. `install_check`'s catalog read
/// (same-name workspace install, pending journals, unmigrated legacy
/// installs), the tracker-self-source guard and the PM agent registry
/// all consult state the offline check does not have; the registry is
/// therefore empty and a concrete `agent:` name is the same unverifiable
/// note `install_check` reports on a host with no registry, never an
/// offline refusal. A bundle relying on that registry still meets it at
/// install-check time — offline validation weakens nothing there.
pub fn check_offline(source: &str) -> Result<Value> {
    check_package(source, false)
}

/// Inspect full package integrity without claiming target compatibility.
/// Contract-specific payload semantics remain the target validator's concern.
pub fn inspect_offline(source: &str) -> Result<Value> {
    check_package(source, true)
}

pub(super) fn check_package(source: &str, inspection: bool) -> Result<Value> {
    let mut report = json!({
        "schema": 1,
        "check": "app-package/1",
        "input": source,
        "agent_registry": "none",
        "stateful_admission": "not reproduced offline — `app catalog install-check` also enforces \
            catalog state (a same-name install, pending journals, an unmigrated legacy install), \
            the tracker-self-source guard and the PM agent registry; a pass here installs nothing \
            and consents to nothing",
        "host": check_host_block()?,
    });
    let compatibility_key = if inspection {
        report["check"] = json!("app-package-inspection/1");
        report["validation"] = json!("package-integrity");
        report["secret_policy"] = json!("no-host-allowlist");
        report["target_compatibility"] = Value::Null;
        report["stateful_admission"] = json!(
            "not assessed — inspection installs, approves and consents to nothing; \
             target contract/schema validation and runtime acceptance are separate"
        );
        "native_compatibility"
    } else {
        "compatibility"
    };
    // A remote source is a transport step — the offline check never
    // fetches, clones or opens the network.
    if source.contains("://") || source.starts_with("git@") {
        return Ok(check_refusal(
            report,
            CHECK_TRANSPORT,
            &Error::rejected(
                "a git or URL source needs the daemon's checked transport — \
                 `app check` accepts a local directory; `builtin:` sources are \
                 retired (CAD-1422)",
            ),
        ));
    }

    // ---- source → a canonical directory. `builtin:<id>` is retired
    // (CAD-1422): `builtin::refuse_retired` returns the retired source
    // refusal, so it never reaches the inventory stage.
    enum Resolved {
        Dir(PathBuf),
    }
    let resolved = (|| -> Result<(Resolved, app::Source)> {
        if let Some(id) = source.strip_prefix(BUILTIN_SOURCE_PREFIX) {
            // `refuse_retired` is the retired refusal; `?` propagates it
            // as this source's refusal.
            crate::issue::app_catalog::builtin::refuse_retired(id)?;
            unreachable!("builtin::refuse_retired always returns the retired refusal");
        }
        let path = Path::new(source);
        if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
            return Err(Error::rejected(format!(
                "app source {source} is a symlink — an app is a real folder"
            )));
        }
        if !path.is_dir() {
            return Err(Error::rejected(if path.exists() {
                format!("app source {source} is a file — it names a folder")
            } else {
                format!(
                    "app source {source} does not exist — `app check` reads a local \
                     directory or `builtin:<catalog id>`"
                )
            }));
        }
        let dir = path
            .canonicalize()
            .map_err(|e| Error::rejected(format!("cannot resolve app source {source}: {e}")))?;
        Ok((
            Resolved::Dir(dir.clone()),
            app::Source::Path {
                path: dir.display().to_string(),
            },
        ))
    })();
    let (resolved, provenance) = match resolved {
        Err(error) => return Ok(check_refusal(report, CHECK_SOURCE, &error)),
        Ok(pair) => pair,
    };
    report["provenance"] = json!(provenance);

    // ---- inventory: the install snapshot — descriptor-relative,
    // grammar-, cap- and UTF-8-checked member reads.
    let files = match resolved {
        Resolved::Dir(dir) => {
            let files = Root::open(&dir).and_then(|root| snapshot(&root, Path::new(""), true));
            match files {
                Err(error) => return Ok(check_refusal(report, CHECK_INVENTORY, &error)),
                Ok(files) => files,
            }
        }
    };
    // Loaded bytes → the per-file table and the digest install-check
    // would return for them.
    report["digest"] = json!(bundle_digest(&files));
    report["files"] = json!(files
        .iter()
        .map(|(rel, text)| json!({
            "path": rel,
            "bytes": text.len() as u64,
            "cap": app::file_cap(rel),
        }))
        .collect::<Vec<_>>());
    report["aggregate"] = json!({
        "bytes": files.values().map(|t| t.len() as u64).sum::<u64>(),
        "cap": app::MAX_APP_BYTES,
    });

    // Both paths validate the complete snapshot; only Native admission requires
    // the observed host requirements. Target-owned contract semantics are not
    // inferred from an integrity pass.
    let texts = files.iter().map(|(n, t)| (n.clone(), t.clone())).collect();
    let validated = if inspection {
        app::inspect_texts(texts, &Default::default(), &[])
    } else {
        app::validate_texts(texts, &Default::default(), &[])
    };
    match validated {
        Ok(validated) => {
            report["ok"] = json!(true);
            report["name"] = json!(validated.manifest.app);
            report["title"] = json!(validated.manifest.title);
            report["version"] = json!(validated.manifest.version);
            report["summary"] = json!(validated.manifest.summary);
            report["listing"] = json!(validated
                .manifest
                .listing
                .as_ref()
                .map(|listing| &listing.value));
            report[compatibility_key] = validated.compatibility;
            report["notes"] = json!(validated.notes);
            report["secret_warnings"] = crate::secret::warnings_json(&validated.secret_warnings);
            Ok(report)
        }
        Err(error) => {
            // A manifest that still parses yields the compat receipt —
            // the unmet requirement is readable even inside the refusal.
            if let Some(manifest) = files
                .get("app.md")
                .and_then(|text| app::parse_manifest(text).ok())
            {
                report[compatibility_key] = manifest
                    .requires
                    .report(&app_compat::host(env!("CARGO_PKG_VERSION"))?);
            }
            Ok(check_refusal(report, CHECK_CONTENT, &error))
        }
    }
}
