use super::*;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;

impl RecordStore {
    /// Resolve a sender binding: the reserved preview ID resolves to
    /// the built-in placeholders without a row; any other ID must
    /// name a saved binding in this installation and context.
    pub(super) fn resolve_binding(
        &self,
        conn: &impl StoreConn,
        context: &str,
        binding_id: Option<&str>,
    ) -> Result<ResolvedBinding> {
        let Some(id) = binding_id else {
            let preview = BindingDraft {
                sender_name: SENDER_NAME,
                sender_address: SENDER_ADDRESS,
                unsubscribe_base: UNSUBSCRIBE_BASE,
                connection_id: None,
            };
            return Ok(ResolvedBinding {
                binding_id: PREVIEW_BINDING_ID.to_string(),
                revision: 0,
                digest: binding_digest(self.install(), context, PREVIEW_BINDING_ID, 0, &preview),
                connection_id: None,
                preview_only: true,
                view: preview_binding_view(),
            });
        };
        let record = self.binding_record(conn, context, id)?;
        Ok(ResolvedBinding {
            binding_id: id.to_string(),
            revision: record.revision,
            digest: record.digest.clone(),
            connection_id: record.connection_id.clone(),
            preview_only: binding_preview_only(),
            view: BindingView {
                sender_name: record.sender_name.clone(),
                sender_address: record.sender_address.clone(),
                unsubscribe_base: record.unsubscribe_base.clone(),
                unsubscribe_url: None,
            },
        })
    }

    fn binding_record(
        &self,
        conn: &impl StoreConn,
        context: &str,
        binding_id: &str,
    ) -> Result<BindingRecord> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(binding_id, "sender binding ID")?;
        let (revision, name, address, base, connection, digest): (
            i64,
            String,
            String,
            String,
            Option<String>,
            String,
        ) = conn
            .query_row(
                "SELECT revision,sender_name,sender_address,unsubscribe_base,connection_id,binding_digest FROM app_sender_bindings WHERE context_id=? AND binding_id=?",
                params![context, binding_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
            .ok_or_else(|| {
                Error::rejected(
                    "email sender binding is unavailable for this installation and context",
                )
            })?;
        Ok(BindingRecord {
            binding_id: binding_id.to_string(),
            revision,
            sender_name: name,
            sender_address: address,
            unsubscribe_base: base,
            connection_id: connection,
            digest,
        })
    }

    fn binding_json(&self, context: &str, record: &BindingRecord) -> Value {
        json!({
            "binding_id": record.binding_id,
            "install_id": self.install(),
            "context_id": context,
            "revision": record.revision,
            "sender": {"name": record.sender_name, "address": record.sender_address},
            "unsubscribe_base": record.unsubscribe_base,
            "connection_id": record.connection_id,
            "preview_only": binding_preview_only(),
            "binding_digest": record.digest,
        })
    }

    /// Save operator-typed preview-only sender material with CAS. The
    /// saved rows preserve the typed binding/content digest boundary
    /// for CAD-785/786, but nothing saved here is verified: the
    /// operator connection proves the operator typed the bytes, never
    /// that an SMTP connection exists, that the sender is authorized,
    /// or that the unsubscribe base carries authority. Every saved
    /// binding resolves `preview_only: true` and final-send
    /// preparation refuses it. The reserved preview ID is
    /// unaddressable here.
    pub fn app_sender_binding_save(
        &self,
        context: &str,
        binding_id: &str,
        expected_revision: Option<i64>,
        draft: &BindingDraft,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(binding_id, "sender binding ID")?;
        if binding_id == PREVIEW_BINDING_ID {
            return Err(Error::rejected(
                "email sender binding ID is reserved for previews",
            ));
        }
        reject_sender_name(draft.sender_name)?;
        if !strict_email(draft.sender_address) {
            return Err(Error::rejected(
                "email sender address exceeds its supported shape or bounds",
            ));
        }
        reject_unsubscribe_base(draft.unsubscribe_base)?;
        if let Some(connection) = draft.connection_id {
            reject_connection_id(connection)?;
        }
        // `write_tx` holds `BEGIN IMMEDIATE` across the revision check
        // + writes: a racing saver blocks on the write lock first, so
        // exactly one revision wins and the loser is stale.
        self.write_tx(|tx| {
            let current: Option<i64> = tx
                .query_opt(
                    "SELECT revision FROM app_sender_bindings WHERE context_id=? AND binding_id=?",
                    params![context, binding_id],
                    |r| r.get(0),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            let revision = match (current, expected_revision) {
                (None, None) => 1,
                (None, Some(_)) => {
                    return Err(Error::rejected(
                        "email sender binding is unknown; save without an expected revision",
                    ));
                }
                (Some(_), None) => {
                    return Err(Error::rejected(
                        "email sender binding already exists; name the observed revision",
                    ));
                }
                (Some(current), Some(expected)) => {
                    if current != expected {
                        return Err(Error::rejected("email sender binding revision is stale"));
                    }
                    current
                        .checked_add(1)
                        .ok_or_else(|| Error::rejected("email sender binding revision exhausted"))?
                }
            };
            let digest = binding_digest(self.install(), context, binding_id, revision, draft);
            if current.is_none() {
                tx.execute(
                    "INSERT INTO app_sender_bindings(context_id,binding_id,revision,sender_name,sender_address,unsubscribe_base,connection_id,binding_digest,created,updated) VALUES(?,?,?,?,?,?,?,?,?,?)",
                    params![context, binding_id, revision, draft.sender_name, draft.sender_address, draft.unsubscribe_base, draft.connection_id, digest, now(), now()],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            } else {
                let changed = tx
                    .execute(
                        "UPDATE app_sender_bindings SET revision=?,sender_name=?,sender_address=?,unsubscribe_base=?,connection_id=?,binding_digest=?,updated=? WHERE context_id=? AND binding_id=? AND revision=?",
                        params![revision, draft.sender_name, draft.sender_address, draft.unsubscribe_base, draft.connection_id, digest, now(), context, binding_id, current],
                    )
                    .map_err(|e| Error::internal(e.to_string()))?;
                if changed != 1 {
                    return Err(Error::rejected("email sender binding revision is stale"));
                }
            }
            tx.execute(
                "INSERT INTO app_sender_binding_revisions(context_id,binding_id,revision,sender_name,sender_address,unsubscribe_base,connection_id,binding_digest,actor,at) VALUES(?,?,?,?,?,?,?,?,'operator',?)",
                params![context, binding_id, revision, draft.sender_name, draft.sender_address, draft.unsubscribe_base, draft.connection_id, digest, now()],
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            Ok(())
        })?;
        Ok(json!({"binding": self.app_sender_binding_show(context, binding_id)?["binding"]}))
    }

    pub fn app_sender_binding_show(&self, context: &str, binding_id: &str) -> Result<Value> {
        let conn = self.conn();
        let record = self.binding_record(&conn, context, binding_id)?;
        Ok(json!({"binding": self.binding_json(context, &record)}))
    }

    /// CAD-1056: the host's own unsubscribe URL shapes for this
    /// context — the preview base and every saved binding base —
    /// so operator HTML cannot link to them.
    pub fn app_unsubscribe_endpoints(
        &self,
        context: &str,
    ) -> Result<Vec<crate::store::app_content_html::HostEndpoint>> {
        use crate::store::app_content_html::HostEndpoint;
        crate::proto::identifier(context, "context ID")?;
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT unsubscribe_base FROM app_sender_bindings WHERE context_id=?")
            .map_err(|e| Error::internal(e.to_string()))?;
        let bases = stmt
            .query_map(params![context], |r| r.get::<_, String>(0))
            .map_err(|e| Error::internal(e.to_string()))?;
        let mut out: Vec<HostEndpoint> = HostEndpoint::binding(UNSUBSCRIBE_BASE)
            .into_iter()
            .collect();
        for base in bases {
            let base = base.map_err(|e| Error::internal(e.to_string()))?;
            out.extend(HostEndpoint::binding(&base));
        }
        Ok(out)
    }

    pub fn app_sender_binding_list(&self, context: &str) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT binding_id FROM app_sender_bindings WHERE context_id=? ORDER BY binding_id LIMIT ?")
            .map_err(|e| Error::internal(e.to_string()))?;
        let found = stmt
            .query_map(params![context, BINDING_LIST_MAX as i64 + 1], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| Error::internal(e.to_string()))?;
        let mut ids = Vec::new();
        for row in found {
            ids.push(row.map_err(|e| Error::internal(e.to_string()))?);
            if ids.len() > BINDING_LIST_MAX {
                return Err(Error::internal(
                    "email sender binding listing exceeds its bound",
                ));
            }
        }
        drop(stmt);
        drop(conn);
        let mut bindings = Vec::with_capacity(ids.len());
        for id in &ids {
            bindings.push(self.app_sender_binding_show(context, id)?["binding"].clone());
        }
        Ok(json!({"bindings": bindings}))
    }
}
