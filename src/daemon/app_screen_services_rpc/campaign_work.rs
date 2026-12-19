use super::*;

impl Shared {
    /// CAD-1827: the paired `crm-campaign-work/v1` operations. Scope is the
    /// proven mount (install + context); `install_id`/`context_id` arrive
    /// from the daemon, never from the frame. `save` is a direct revision-CAS
    /// write: the actor is derived from the authenticated caller, and the
    /// content revision is read inside the same transaction. Neither
    /// operation approves, sends or publishes anything.
    pub(in crate::daemon) fn rpc_crm_campaign_work(
        self: &Arc<Self>,
        method: &str,
        params: &Value,
        peer_pid: u32,
        proof: Option<&ScreenServiceProof>,
    ) -> Result<Value> {
        use crate::issue::app_campaign_work::{self as work, WorkPatch};
        Self::screen_service_method(proof, method)?;
        self.operator_connection("campaign work", params, peer_pid)?;
        let allowed: &[&str] = match method {
            "crm_campaign_work_show" => &["install_id", "context_id", "campaign_id"],
            "crm_campaign_work_save" => &[
                "install_id",
                "context_id",
                "campaign_id",
                "expected_revision",
                "assignee",
                "due_at",
                "status",
                "blocked_reason",
                "public_session",
            ],
            _ => return Err(Error::invalid("invalid", "unknown campaign work method")),
        };
        let fields = params
            .as_object()
            .ok_or_else(|| Error::invalid("invalid", "campaign work payload must be an object"))?;
        for key in fields.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(Error::invalid(
                    "invalid",
                    "campaign work payload has unsupported fields",
                ));
            }
        }
        // A screen call derives install/context from the private proof, never
        // from frame fields; a native call takes them from the operator caller.
        let install = match proof {
            Some(proof) => proof.install().to_string(),
            None => required_str(params, "install_id")?.to_string(),
        };
        let context = match proof {
            Some(proof) => proof.context()?.to_string(),
            None => required_str(params, "context_id")?.to_string(),
        };
        let campaign = required_str(params, "campaign_id")?.to_string();
        work::check_campaign_id(&campaign)?;
        // The source identity is the installed package's own app tag — never
        // a frame field and never an app-name branch on the host.
        let pm = self.pm_at(&self.pm_dir()?)?;
        let app = workspace::with_runtime_read(&pm, &install, |description, _| {
            description
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .ok_or_else(|| Error::rejected("installation app identity unavailable"))
        })?;
        if method == "crm_campaign_work_show" {
            return self.screen_service_scope(&install, &context, true, proof, || {
                let records =
                    crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
                records.app_campaign_work_facts(&context, &campaign, &app)
            });
        }
        let expected_revision = params
            .get("expected_revision")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                Error::invalid(
                    "invalid_body",
                    "a campaign work save needs the revision it was read at",
                )
            })?;
        let human = self.verified_owner_human(params)?;
        // Refuses before the installation/context or record file is touched.
        let actor = super::super::app_works_rpc::works_actor(human.as_ref())?;
        let patch = WorkPatch::from_body(&campaign_work_values(params))?;
        self.screen_service_scope(&install, &context, true, proof, || {
            let records = crate::store::app_records::RecordStore::open(&self.state_dir, &install)?;
            records.app_campaign_work_save(
                &context,
                &campaign,
                expected_revision,
                &patch,
                &actor,
                &app,
            )
        })
    }

    /// CAD-1827: authorized discovery of campaign-work sources. The host
    /// enumerates installed packages by the `crm-campaign-work` contract and
    /// their declared `campaign-work.show` operation — never by app name —
    /// and names only the contexts that are still live. No caller scope is
    /// accepted: the host's own catalog is the only input.
    pub(in crate::daemon) fn rpc_crm_campaign_work_sources(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        self.operator_connection("campaign work sources", params, peer_pid)?;
        if params.as_object().is_none_or(|fields| !fields.is_empty()) {
            return Err(Error::invalid(
                "invalid",
                "campaign work sources takes no fields",
            ));
        }
        self.campaign_work_inventory()
    }

    /// The discovery itself, after the caller's admission. CAD-2379: the
    /// calendar read shares it, so both name the same live sources.
    pub(in crate::daemon) fn campaign_work_inventory(&self) -> Result<Value> {
        use crate::issue::app_campaign_work as work;
        let pm = self.pm_at(&self.pm_dir()?)?;
        let listed = workspace::list(&pm)?;
        let rows = match listed {
            Value::Array(rows) => rows,
            _ => return Err(Error::internal("installation catalog is unavailable")),
        };
        if rows.len() > CAMPAIGN_WORK_SOURCES_MAX {
            return Err(Error::rejected(
                "installation catalog exceeds the campaign work discovery bound",
            ));
        }
        let mut sources = Vec::new();
        // A source whose inspection fails is reported, never dropped: the
        // inventory says `partial` and names it without any recorded values.
        let mut unavailable = Vec::new();
        for row in rows {
            if row.get("removed").is_some_and(|removed| !removed.is_null()) {
                continue;
            }
            let (Some(install), Some(app)) = (row["install_id"].as_str(), row["name"].as_str())
            else {
                continue;
            };
            let inspected = workspace::with_runtime_read(&pm, install, |_, files| {
                Ok(app_screen_pkg::campaign_work_source(files))
            });
            match inspected {
                // Valid non-participation: the package never claimed the
                // contract, so it is simply not a source.
                Ok(app_screen_pkg::CampaignWorkSource::NotDeclared) => continue,
                Ok(app_screen_pkg::CampaignWorkSource::Served) => {
                    let contexts = self
                        .store
                        .app_context_list(install)?
                        .get("contexts")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|context| context["state"] == "active")
                        .filter_map(|context| context["id"].as_str().map(str::to_string))
                        .collect::<Vec<String>>();
                    sources.push(json!({"install_id": install, "app": app, "contexts": contexts}));
                }
                Ok(app_screen_pkg::CampaignWorkSource::Unavailable(reason)) => {
                    unavailable.push(json!({"install_id": install, "app": app, "reason": reason}));
                }
                // The installation changed or disappeared after the catalog
                // read: it cannot be inspected, so it cannot be called a
                // non-source either.
                Err(_) => unavailable.push(json!({
                    "install_id": install,
                    "app": app,
                    "reason": "installation changed during discovery",
                })),
            }
        }
        let state = if unavailable.is_empty() {
            "ok"
        } else {
            "partial"
        };
        Ok(json!({
            "contract": work::CONTRACT,
            "state": state,
            "sources": sources,
            "unavailable": unavailable,
        }))
    }

    /// CAD-1827: the authorized core-facing read. Scope comes from verified
    /// host state: the installation's own live package must serve
    /// `campaign-work.show` and the context must be live, otherwise the
    /// contract's `forbidden` shape is returned and no row is read. A
    /// caller-supplied `expected_revision` that no longer matches yields
    /// `stale` with revision tokens only.
    pub(in crate::daemon) fn rpc_crm_campaign_work_read(
        &self,
        params: &Value,
        peer_pid: u32,
    ) -> Result<Value> {
        use crate::issue::app_campaign_work::{self as work, Access, ReadInput};
        self.operator_connection("campaign work read", params, peer_pid)?;
        let allowed: &[&str] = &[
            "install_id",
            "context_id",
            "campaign_id",
            "expected_revision",
        ];
        let fields = params
            .as_object()
            .ok_or_else(|| Error::invalid("invalid", "campaign work read must be an object"))?;
        for key in fields.keys() {
            if !allowed.contains(&key.as_str()) {
                return Err(Error::invalid(
                    "invalid",
                    "campaign work read has unsupported fields",
                ));
            }
        }
        let install = required_str(params, "install_id")?;
        crate::proto::identifier(install, "installation ID")?;
        let context = required_str(params, "context_id")?;
        crate::proto::identifier(context, "context ID")?;
        let campaign = required_str(params, "campaign_id")?;
        work::check_campaign_id(campaign)?;
        let expected = match params.get("expected_revision") {
            None => None,
            Some(value) => Some(
                value
                    .as_i64()
                    .filter(|revision| *revision >= 0)
                    .ok_or_else(|| {
                        Error::invalid(
                            "invalid",
                            "expected_revision must be a non-negative integer",
                        )
                    })?,
            ),
        };
        let pm = self.pm_at(&self.pm_dir()?)?;
        // PM snapshot -> release fence -> active-context proof -> live package
        // declaration, all held through the record open and read, exactly like
        // `screen_service_scope`. A context archived, an installation removed
        // or a bundle updated after the proof therefore cannot be read as an
        // authorized source.
        workspace::with_runtime_snapshot(&pm, install, |description, files| {
            let app = description["name"]
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| Error::rejected("installation app identity unavailable"))?
                .to_string();
            let _release = self
                .app_screen
                .app_release_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let context_live = match self.store.app_context_proof(install, context) {
                Ok(_) => true,
                // An unknown or archived context is not an authorized source.
                Err(error) if error.kind() == "rejected" => false,
                Err(error) => return Err(error),
            };
            let declared = app_screen_pkg::campaign_work_source(files)
                == app_screen_pkg::CampaignWorkSource::Served;
            if !context_live || !declared {
                return Ok(work::read(ReadInput {
                    app: &app,
                    install,
                    context: Some(context),
                    campaign,
                    work: None,
                    content: None,
                    readiness: None,
                    access: Access::Forbidden,
                    expected_revision: None,
                }));
            }
            let records = crate::store::app_records::RecordStore::open(&self.state_dir, install)?;
            records.app_campaign_work_read(context, campaign, &app, Access::Authorized, expected)
        })
    }
}
