use super::*;

/// Read-only proposal. The returned new digest is required by `upgrade`.
#[doc(hidden)]
pub fn upgrade_check(
    pm: &Pm,
    id: &str,
    source: &str,
    expected_digest: &str,
    expected_generation: &str,
    catalogue: &CatalogueClaim,
) -> Result<Value> {
    upgrade_check_from(
        pm,
        id,
        source,
        expected_digest,
        expected_generation,
        catalogue,
        CatalogueDirectory::Configured,
    )
}

pub(in crate::issue::app_catalog) fn upgrade_check_from(
    pm: &Pm,
    id: &str,
    source: &str,
    expected_digest: &str,
    expected_generation: &str,
    catalogue: &CatalogueClaim,
    directory: CatalogueDirectory<'_>,
) -> Result<Value> {
    let id = InstallationId::parse(id)?;
    let (files, validated, provenance) = upgrade_bundle(pm, source)?;
    let (entry_name, old_files, existing, old_manifest) = optimistic(pm, || {
        let root = Root::open(&pm.dir)?;
        let (catalog, _) = current(&root)?;
        let entry = catalog
            .installations
            .get(&id)
            .ok_or_else(|| Error::rejected("unknown installation ID"))?;
        if entry.storage != Storage::Workspace
            || entry.project.is_some()
            || entry.app != validated.manifest.app
        {
            return Err(Error::rejected(
                "upgrade proposal changes workspace app identity",
            ));
        }
        if hash(&yaml(&catalog)?) != expected_generation {
            return Err(Error::rejected("workspace catalog generation is stale"));
        }
        let (old_bundle, record_path) = entry.paths(&id);
        let old_files = snapshot(&root, &old_bundle, false)?;
        if bundle_digest(&old_files) != expected_digest {
            return Err(Error::rejected("workspace installation digest is stale"));
        }
        let installed = record(&required(&root, &record_path, RECORD_CAP)?, &entry.app)?;
        let old_manifest = app::parse_manifest(
            old_files
                .get("app.md")
                .ok_or_else(|| Error::rejected("installed bundle has no manifest"))?,
        )?;
        // Published state must still be what was read.
        catalog.require_current(&root)?;
        let name = entry.app.clone();
        Ok((name, old_files, installed.catalogue, old_manifest))
    })?;
    let new_digest = bundle_digest(&files);
    if new_digest == expected_digest {
        return Err(Error::rejected("upgrade bundle is unchanged"));
    }
    let decision = catalogue_decision(
        existing.as_ref(),
        catalogue,
        true,
        Some(&old_manifest.version),
        &validated.manifest,
        &new_digest,
        directory,
    )?;
    Ok(json!({"schema":1,"install_id":&*id,"name":entry_name,
        "version":validated.manifest.version,"source":provenance,
        "catalogue":decision.origin,
        "expected_digest":expected_digest,"expected_generation":expected_generation,
        "digest":new_digest,"structural_diff":structural_diff(&old_files,&files),
        "access_diff":declared_access_changes(Some(&old_manifest), &validated.manifest),
        "committed":false,"approved":false,"compatibility":validated.compatibility,"notes":validated.notes,
        "secret_warnings":crate::secret::warnings_json(&validated.secret_warnings)}))
}

/// The daemon owns the operator proof. `preflight` runs under the PM lock,
/// which is also the run-creation lock, before any upgrade journal is staged.
/// It returns the compatibility report plus, per configured binding pinned
/// to the replaced bundle whose slot declaration is byte-identical between
/// the old and new bundles, the receipt to carry (CAD-1140). `deliver` runs
/// inside `apply_upgrade`, after every journal check and under the same lock,
/// and writes those carries in the upgrade's one store transaction — a row
/// that changed since preflight loses its CAS and is skipped, leaving its old
/// receipt on the rebind/drift path.
#[doc(hidden)]
pub fn upgrade(
    pm: &Pm,
    request: &UpgradeRequest<'_>,
    preflight: impl FnOnce(
        &BTreeMap<String, String>,
        &app::Manifest,
    ) -> Result<(Value, BTreeMap<String, Value>)>,
    deliver: impl FnOnce(&UpgradeJournal) -> Result<Vec<String>>,
) -> Result<Value> {
    upgrade_tracked(pm, request, preflight, deliver, &Cell::new(false))
}

pub fn upgrade_with_outcome(
    pm: &Pm,
    request: &UpgradeRequest<'_>,
    preflight: impl FnOnce(
        &BTreeMap<String, String>,
        &app::Manifest,
    ) -> Result<(Value, BTreeMap<String, Value>)>,
    deliver: impl FnOnce(&UpgradeJournal) -> Result<Vec<String>>,
    operation_id: Option<&str>,
) -> Result<Value> {
    if operation_id.is_none() {
        return upgrade(pm, request, preflight, deliver);
    }
    let started = Cell::new(false);
    let result = upgrade_tracked(pm, request, preflight, deliver, &started);
    hosted_mutation_outcome(result, started.get(), operation_id, "update")
}

pub(super) fn upgrade_tracked(
    pm: &Pm,
    request: &UpgradeRequest<'_>,
    preflight: impl FnOnce(
        &BTreeMap<String, String>,
        &app::Manifest,
    ) -> Result<(Value, BTreeMap<String, Value>)>,
    deliver: impl FnOnce(&UpgradeJournal) -> Result<Vec<String>>,
    mutation_started: &Cell<bool>,
) -> Result<Value> {
    let id = InstallationId::parse(request.id)?;
    let source = request.source;
    let expected_digest = request.expected_digest;
    let expected_generation = request.expected_generation;
    let request_id = request.request_id;
    crate::proto::identifier(request_id, "upgrade request ID")?;
    if !source.starts_with(BUILTIN_SOURCE_PREFIX)
        && !Path::new(source).is_absolute()
        && !source.contains("://")
        && !source.starts_with("git@")
    {
        return Err(Error::rejected(
            "workspace local source must be an absolute path",
        ));
    }
    if !source.starts_with(BUILTIN_SOURCE_PREFIX) {
        validate_source_transport(source)?;
    }
    // Completed request replay must not depend on a mutable/missing source.
    {
        let _lock = pm.lock()?;
        let root = Root::open(&pm.dir)?;
        let (catalog, _) = current(&root)?;
        if let Some(row) = committed_upgrade_repeat(pm, &root, &catalog, &id, request, None)? {
            return Ok(row);
        }
    }
    let (files, validated, provenance) = upgrade_bundle(pm, source)?;
    let new_digest = bundle_digest(&files);
    if let CatalogueClaim::Locator(locator) = request.catalogue {
        if locator.digest != request.expected_new_digest {
            return Err(Error::rejected(
                "catalogue digest does not match the expected new digest",
            ));
        }
    }
    let (seen_catalogue, seen_version) = optimistic(pm, || {
        let root = Root::open(&pm.dir)?;
        let (catalog, _) = current(&root)?;
        let entry = catalog
            .installations
            .get(&id)
            .ok_or_else(|| Error::rejected("unknown installation ID"))?;
        let (bundle, record_path) = entry.paths(&id);
        let old_files = snapshot(&root, &bundle, false)?;
        let installed = record(&required(&root, &record_path, RECORD_CAP)?, &entry.app)?;
        let old_manifest = app::parse_manifest(
            old_files
                .get("app.md")
                .ok_or_else(|| Error::rejected("installed bundle has no manifest"))?,
        )?;
        Ok((installed.catalogue, old_manifest.version))
    })?;
    let decision = catalogue_decision(
        seen_catalogue.as_ref(),
        request.catalogue,
        true,
        Some(&seen_version),
        &validated.manifest,
        &new_digest,
        request.directory,
    )?;
    let _lock = pm.lock()?;
    let root = Root::open(&pm.dir)?;
    let (mut catalog, before_catalog) = current(&root)?;
    let before_catalog =
        before_catalog.ok_or_else(|| Error::rejected("workspace catalog is missing"))?;
    if let Some(row) =
        committed_upgrade_repeat(pm, &root, &catalog, &id, request, Some(&new_digest))?
    {
        return Ok(row);
    }
    let journal_path = upgrade_journal_path(&id, request_id);
    let entry = catalog
        .installations
        .get(&id)
        .ok_or_else(|| Error::rejected("unknown installation ID"))?;
    if entry.storage != Storage::Workspace || entry.project.is_some() {
        return Err(Error::rejected(
            "upgrade requires an exact workspace installation ID",
        ));
    }
    if validated.manifest.app != entry.app {
        return Err(Error::rejected(
            "upgrade cannot change the installed app identity",
        ));
    }
    if hash(&yaml(&catalog)?) != expected_generation {
        return Err(Error::rejected("workspace catalog generation is stale"));
    }
    let (old_bundle, record_path) = entry.paths(&id);
    let old_files = snapshot(&root, &old_bundle, false)?;
    if bundle_digest(&old_files) != expected_digest {
        return Err(Error::rejected("workspace installation digest is stale"));
    }
    if new_digest != request.expected_new_digest {
        return Err(Error::rejected(
            "proposed workspace bundle digest changed since upgrade check",
        ));
    }
    if new_digest == expected_digest {
        return Err(Error::rejected("upgrade bundle is unchanged"));
    }
    let (compatibility, carried) = preflight(&files, &validated.manifest)?;
    let before_record = required(&root, &record_path, RECORD_CAP)?;
    let mut next_record = record(&before_record, &entry.app)?;
    if next_record.install_id != *id {
        return Err(Error::rejected(
            "upgrade record has a different installation ID",
        ));
    }
    if next_record.catalogue != seen_catalogue {
        return Err(Error::rejected(
            "catalogue origin changed since the upgrade was checked",
        ));
    }
    let old_manifest = app::parse_manifest(
        old_files
            .get("app.md")
            .ok_or_else(|| Error::rejected("installed bundle has no manifest"))?,
    )?;
    if old_manifest.version != seen_version {
        return Err(Error::rejected(
            "installed version changed since the upgrade was checked",
        ));
    }
    next_record.source = provenance;
    next_record.catalogue = decision.origin.clone();
    next_record.updated_at = Some(crate::issue::time::iso(crate::issue::time::now_epoch()));
    let entry = catalog.installations.get_mut(&id).unwrap();
    entry.bundle_revision = Some(new_digest.trim_start_matches("sha256:").to_string());
    catalog.validate()?;
    let journal = UpgradeJournal {
        schema: 1,
        id: id.clone(),
        request_id: request_id.to_string(),
        source: source.to_string(),
        expected_digest: expected_digest.to_string(),
        expected_generation: expected_generation.to_string(),
        expected_new_digest: request.expected_new_digest.to_string(),
        before_catalog,
        after_catalog: yaml(&catalog)?,
        before_record,
        after_record: yaml(&next_record)?,
        bindings: carried.into_iter().collect(),
        catalogue: decision.origin,
        catalogue_manual: decision.manual,
        diff: structural_diff(&old_files, &files),
        compatibility,
        files,
    };
    let journal_text = yaml(&journal)?;
    if journal_text.len() as u64 > JOURNAL_CAP {
        return Err(Error::rejected(
            "workspace upgrade journal exceeds its limit",
        ));
    }
    mutation_started.set(true);
    root.mkdir(Path::new(".apps/upgrade-journals"))?;
    root.mkdir(&Path::new(".apps/upgrade-journals").join(&*id))?;
    root.put(&journal_path, &journal_text)?;
    root.put(
        Path::new(UPGRADE_PENDING),
        &yaml(&json!({"install_id":&*id,"request_id":request_id}))?,
    ).map_err(|error| {
        Error::internal(format!("workspace upgrade marker incomplete ({}); retained journal can be resumed with `cadence app catalog upgrade-recover {} --request-id {}`", error.kind(), &*id, request_id))
    })?;
    let foreign = apply_upgrade(pm, &root, &journal, Some(deliver)).map_err(|error| {
        Error::internal(format!("workspace upgrade delivery incomplete ({}); recover with `cadence app catalog upgrade-recover {} --request-id {}`", error.kind(), &*id, request_id))
    })?;
    let mut row = describe(&root, &catalog, &id)?;
    row["committed"] = json!(true);
    row["foreign_files"] = json!(foreign);
    row["structural_diff"] = journal.diff;
    row["compatibility"] = journal.compatibility;
    Ok(row)
}

pub(super) fn apply_upgrade<F: FnOnce(&UpgradeJournal) -> Result<Vec<String>>>(
    pm: &Pm,
    root: &Root,
    journal: &UpgradeJournal,
    deliver: Option<F>,
) -> Result<Vec<String>> {
    if journal.schema != 1 || journal.files.is_empty() || journal.files.len() > 128 {
        return Err(Error::rejected("unsupported workspace upgrade journal"));
    }
    if bundle_digest(&journal.files) != journal.expected_new_digest {
        return Err(Error::rejected(
            "upgrade journal bundle differs from the reviewed new digest",
        ));
    }
    let pending = required(root, Path::new(UPGRADE_PENDING), RECORD_CAP)?;
    let expected_pending =
        yaml(&json!({"install_id":&*journal.id,"request_id":journal.request_id}))?;
    if pending != expected_pending {
        return Err(Error::rejected("another workspace upgrade is pending"));
    }
    let before: Catalog = decode(&journal.before_catalog)?;
    let after: Catalog = decode(&journal.after_catalog)?;
    before.validate()?;
    after.validate()?;
    let old_entry = before
        .installations
        .get(&journal.id)
        .ok_or_else(|| Error::rejected("upgrade journal lacks the old installation"))?;
    let new_entry = after
        .installations
        .get(&journal.id)
        .ok_or_else(|| Error::rejected("upgrade journal lacks the new installation"))?;
    if old_entry.storage != Storage::Workspace
        || old_entry.project.is_some()
        || new_entry.storage != Storage::Workspace
        || new_entry.project.is_some()
        || old_entry.app != new_entry.app
        || new_entry.bundle_revision.as_deref()
            != Some(bundle_digest(&journal.files).trim_start_matches("sha256:"))
    {
        return Err(Error::rejected(
            "upgrade journal changes installation identity",
        ));
    }
    let mut changed = before.clone();
    changed
        .installations
        .insert(journal.id.clone(), new_entry.clone());
    if changed != after || hash(&yaml(&before)?) != journal.expected_generation {
        return Err(Error::rejected(
            "upgrade journal changes more than one installation",
        ));
    }
    let old = record(&journal.before_record, &old_entry.app)?;
    let next = record(&journal.after_record, &new_entry.app)?;
    if old.install_id != *journal.id
        || next.install_id != *journal.id
        || old.bindings != next.bindings
        || old.team != next.team
        || old.installed_at != next.installed_at
        || old.installed_by != next.installed_by
    {
        return Err(Error::rejected(
            "upgrade journal changes installation authority or identity",
        ));
    }
    if next.catalogue != journal.catalogue
        || (journal.catalogue_manual && next.catalogue.is_some())
        || (!journal.catalogue_manual && old.catalogue.is_some() && journal.catalogue.is_none())
    {
        return Err(Error::rejected(
            "upgrade journal changes catalogue provenance",
        ));
    }
    if let (Some(previous), Some(origin)) = (&old.catalogue, &next.catalogue) {
        if previous.id != origin.id {
            return Err(Error::rejected("upgrade journal changes the catalogue id"));
        }
    }
    // CAD-1140: the carry set the journal stages is the one apply
    // delivers — every receipt still pinned to the replaced digest, each
    // `install_id`/`context.install_id` naming this installation. A
    // widened or missing declaration never reaches here: preflight already
    // dropped it from the carry set.
    if !upgrade_bindings_valid(&journal.bindings, &journal.expected_digest)
        || journal
            .bindings
            .keys()
            .any(|id| !crate::proto::identifier(id, "binding id").is_ok())
        || !deliverable_bindings(journal, &journal.id)
    {
        return Err(Error::rejected(
            "upgrade journal carries a receipt outside the replaced bundle",
        ));
    }
    let (old_bundle, record_path) = old_entry.paths(&journal.id);
    if bundle_digest(&snapshot(root, &old_bundle, false)?) != journal.expected_digest {
        return Err(Error::rejected(
            "old workspace bundle changed after upgrade staging",
        ));
    }
    let (agents, agent_sources) = workflow::known_agents(&pm.dir, None, &[]);
    let validated = app::validate_texts(
        journal
            .files
            .iter()
            .map(|(name, text)| (name.clone(), text.clone()))
            .collect(),
        &agents,
        &agent_sources,
    )?;
    if validated.manifest.app != old_entry.app {
        return Err(Error::rejected("upgrade manifest changes app identity"));
    }
    if let Some(origin) = &next.catalogue {
        if origin.version != validated.manifest.version
            || origin.digest != journal.expected_new_digest
        {
            return Err(Error::rejected(
                "upgrade journal catalogue locator does not match the package",
            ));
        }
    }
    for (name, text) in &journal.files {
        if !member_path_ok(name) || text.len() as u64 > app::file_cap(name) {
            return Err(Error::rejected(
                "unsafe or oversized upgrade journal bundle file",
            ));
        }
    }
    let observed = required(root, Path::new(CATALOG), CATALOG_CAP)?;
    if observed != journal.before_catalog && observed != journal.after_catalog {
        return Err(Error::rejected(
            "workspace catalog diverged after upgrade staging",
        ));
    }
    let observed_record = required(root, &record_path, RECORD_CAP)?;
    if observed_record != journal.before_record && observed_record != journal.after_record {
        return Err(Error::rejected(
            "workspace record diverged after upgrade staging",
        ));
    }
    let (bundle, _) = new_entry.paths(&journal.id);
    let base = Path::new(".apps/installations").join(&*journal.id);
    root.mkdir(&base.join("revisions"))?;
    root.mkdir(bundle.parent().unwrap())?;
    root.mkdir(&bundle)?;
    let mut paths = vec![
        pm.dir.join(CATALOG),
        pm.dir
            .join(upgrade_journal_path(&journal.id, &journal.request_id)),
        pm.dir.join(&record_path),
    ];
    for (name, text) in &journal.files {
        let path = Path::new(name);
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            mkdir_parents(root, &bundle.join(parent))?;
        }
        let target = bundle.join(path);
        match root.read(&target, CATALOG_CAP)? {
            Some(current) if current != *text => {
                return Err(Error::rejected("new bundle changed after staging"))
            }
            Some(_) => {}
            None => root.put(&target, text)?,
        }
        paths.push(pm.dir.join(target));
    }
    if snapshot(root, &bundle, false)? != journal.files {
        return Err(Error::rejected(
            "new bundle inventory differs from upgrade journal",
        ));
    }
    root.put(&record_path, &journal.after_record)?;
    root.put(Path::new(CATALOG), &journal.after_catalog)?;
    let foreign = write::commit(
        pm,
        &paths,
        &format!(
            "workspace app {} upgraded ({})",
            old_entry.app, &*journal.id
        ),
        &[],
        "operator",
    )?;
    // CAD-1140: with the new bundle committed, carry the journaled
    // bindings onto its digest in one store transaction — still under
    // the PM lock, so the receipts land with the publication they pin.
    // A binding that moved since preflight is skipped by the carry CAS and
    // stays on its old pin; recovery can safely replay the retained journal.
    if let Some(deliver) = deliver {
        deliver(journal)?;
    }
    root.remove(Path::new(UPGRADE_PENDING))?;
    Ok(foreign
        .into_iter()
        .filter(|path| path != UPGRADE_PENDING)
        .collect())
}

/// `deliver` is the same binding carry the original `upgrade` staged: a
/// recovery replays the retained journal's checked receipts verbatim,
/// still under the PM lock and still under each binding's CAS.
pub fn upgrade_recover(
    pm: &Pm,
    id: &str,
    request_id: &str,
    deliver: impl FnOnce(&UpgradeJournal) -> Result<Vec<String>>,
) -> Result<Value> {
    let id = InstallationId::parse(id)?;
    crate::proto::identifier(request_id, "upgrade request ID")?;
    let _lock = pm.lock()?;
    let root = Root::open(&pm.dir)?;
    let journal: UpgradeJournal = decode(&required(
        &root,
        &upgrade_journal_path(&id, request_id),
        JOURNAL_CAP,
    )?)?;
    if journal.id != id || journal.request_id != request_id {
        return Err(Error::rejected(
            "upgrade journal identity differs from filename",
        ));
    }
    let pending_path = Path::new(UPGRADE_PENDING);
    if root.read(pending_path, RECORD_CAP)?.is_none() {
        no_pending(&root)?;
        let observed = required(&root, Path::new(CATALOG), CATALOG_CAP)?;
        if journal.schema != 1
            || bundle_digest(&journal.files) != journal.expected_new_digest
            || (observed != journal.before_catalog && observed != journal.after_catalog)
        {
            return Err(Error::rejected(
                "retained upgrade journal is not safe to resume",
            ));
        }
        let (agents, agent_sources) = workflow::known_agents(&pm.dir, None, &[]);
        app::validate_texts(
            journal
                .files
                .iter()
                .map(|(name, text)| (name.clone(), text.clone()))
                .collect(),
            &agents,
            &agent_sources,
        )?;
        root.put(
            pending_path,
            &yaml(&json!({"install_id":&*id,"request_id":request_id}))?,
        )?;
    }
    let foreign = apply_upgrade(pm, &root, &journal, Some(deliver))?;
    let catalog = Catalog::load(&pm.dir)?;
    let mut row = describe(&root, &catalog, &id)?;
    row["committed"] = json!(true);
    row["foreign_files"] = json!(foreign);
    row["structural_diff"] = journal.diff;
    row["compatibility"] = journal.compatibility;
    Ok(row)
}

pub(super) fn apply(pm: &Pm, root: &Root, journal: &InstallJournal) -> Result<Vec<String>> {
    if journal.schema != 1 || journal.files.len() > 256 || journal.files.is_empty() {
        return Err(Error::rejected("unsupported workspace install journal"));
    }
    let pending = required(root, Path::new(INSTALL_PENDING), RECORD_CAP)?;
    if pending != journal.id.to_string() {
        return Err(Error::rejected("another workspace installation is pending"));
    }
    let staged: Catalog = decode(&journal.after_catalog)?;
    staged.validate()?;
    let entry = staged
        .installations
        .get(&journal.id)
        .ok_or_else(|| Error::rejected("journal missing installation"))?;
    let record = record(&journal.record, &entry.app)?;
    if entry.storage != Storage::Workspace
        || entry.project.is_some()
        || record.install_id != journal.id.to_string()
        || !record.team.is_empty()
        || !record.bindings.is_empty()
    {
        return Err(Error::rejected(
            "workspace journal cannot import authority or change installation identity",
        ));
    }
    let mut expected: Catalog = journal
        .before_catalog
        .as_deref()
        .map(decode)
        .transpose()?
        .unwrap_or_default();
    if expected
        .installations
        .insert(journal.id.clone(), entry.clone())
        .is_some()
        || expected != staged
    {
        return Err(Error::rejected(
            "journal must add exactly one new installation",
        ));
    }
    let observed = root.read(Path::new(CATALOG), CATALOG_CAP)?;
    if observed != journal.before_catalog && observed.as_deref() != Some(&journal.after_catalog) {
        return Err(Error::rejected("catalog diverged after install staging; retained journal requires operator investigation"));
    }
    let (agents, agent_sources) = workflow::known_agents(&pm.dir, None, &[]);
    let validated = app::validate_texts(
        journal
            .files
            .iter()
            .map(|(name, text)| (name.clone(), text.clone()))
            .collect(),
        &agents,
        &agent_sources,
    )?;
    if validated.manifest.app != record.app {
        return Err(Error::rejected(
            "staged manifest identity differs from installation record",
        ));
    }
    for (name, text) in &journal.files {
        if !member_path_ok(name) || text.len() as u64 > app::file_cap(name) {
            return Err(Error::rejected("unsafe or oversized journal bundle file"));
        }
    }
    root.mkdir(Path::new(".apps/installations"))?;
    let base = Path::new(".apps/installations").join(&*journal.id);
    root.mkdir(&base)?;
    let bundle = base.join("bundle");
    root.mkdir(&bundle)?;
    let mut paths = vec![
        pm.dir.join(CATALOG),
        pm.dir.join(journal_path(&journal.id)),
        pm.dir.join(base.join("record.yaml")),
    ];
    for (name, text) in &journal.files {
        if !member_path_ok(name) || text.len() as u64 > CATALOG_CAP {
            return Err(Error::rejected("unsafe or oversized journal bundle file"));
        }
        let path = Path::new(name);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            mkdir_parents(root, &bundle.join(parent))?;
        }
        let target = bundle.join(path);
        match root.read(&target, CATALOG_CAP)? {
            Some(current) if current != *text => {
                return Err(Error::rejected("workspace bundle changed after staging"))
            }
            Some(_) => {}
            None => root.put(&target, text)?,
        }
        paths.push(pm.dir.join(target));
    }
    let target = base.join("record.yaml");
    match root.read(&target, RECORD_CAP)? {
        Some(current) if current != journal.record => {
            return Err(Error::rejected("workspace record changed after staging"))
        }
        Some(_) => {}
        None => root.put(&target, &journal.record)?,
    }
    for (name, text) in &journal.files {
        if required(root, &bundle.join(name), CATALOG_CAP)? != *text {
            return Err(Error::rejected("staged bundle changed before publication"));
        }
    }
    if snapshot(root, &bundle, false)? != journal.files {
        return Err(Error::rejected(
            "staged bundle inventory differs from retained journal",
        ));
    }
    root.put(Path::new(CATALOG), &journal.after_catalog)?;
    // Keep pending on Git failure: the durable journal supports explicit retry;
    // reads refuse rather than report an installation as delivered.
    let foreign = write::commit(
        pm,
        &paths,
        &format!("workspace app {} installed ({})", entry.app, &*journal.id),
        &[],
        "operator",
    )?;
    root.remove(Path::new(INSTALL_PENDING))?;
    Ok(foreign
        .into_iter()
        .filter(|path| path != INSTALL_PENDING)
        .collect())
}

pub fn recover(pm: &Pm, state: &Path, id: &str) -> Result<Value> {
    let _ = state; // The daemon proves the calling connection before this backend.
    let id = InstallationId::parse(id)?;
    let _lock = pm.lock()?;
    let root = Root::open(&pm.dir)?;
    let journal: InstallJournal = decode(&required(&root, &journal_path(&id), JOURNAL_CAP)?)?;
    if journal.id != id {
        return Err(Error::rejected("journal identity differs from filename"));
    }
    let foreign = apply(pm, &root, &journal)?;
    let catalog = Catalog::load(&pm.dir)?;
    let mut row = describe(&root, &catalog, &id)?;
    row["committed"] = json!(true);
    row["foreign_files"] = json!(foreign);
    Ok(row)
}
