use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::super::{app_capabilities, app_runs, now, Store, StoreConn, WriteTxn};
use super::{
    canonical_sha256, checked_image_origin, media_pin_digest_refusal, row_media_asset, valid_id,
    valid_media_job_id, Creator, MediaAsset, MediaContextImage, MediaOriginalProof,
    OriginalDescriptor, ORIGINAL_REF_MAX,
};
use crate::error::{Error, Result};

impl Store {
    /// CAD-1365 atomic producer association, run inside
    /// `app_capability_record`'s already-open write tx AFTER the new
    /// immutable receipt row exists and BEFORE its event — one commit
    /// covers receipt, asset and origin, and a refusal here rolls the
    /// receipt back with them.
    ///
    /// Eligibility is narrow: only the trusted adapter's
    /// `kind:"media.generated.image"` result that carries its claimed
    /// `original_artifact` descriptor catalogs an original. Every other
    /// result — non-image kinds, image outcomes with no original
    /// provenance — records its receipt exactly as before and invents
    /// no catalog row. An eligible outcome whose provenance fails its
    /// closed checks refuses the whole record; it is never silently
    /// skipped. The replay path returns the existing receipt before
    /// this runs, so an identical record leaves ONE asset.
    ///
    /// The run row is read inside THIS tx: the stored snapshot must
    /// hash to both `snapshot_digest` and the approved digest before
    /// any attribution — a corrupt or post-freeze-rewritten snapshot
    /// refuses atomically. `creator` is taken ONLY from that verified
    /// frozen snapshot; an absent legacy attribution is `unknown`, and
    /// a malformed one refuses. No caller field, actor, frame or person
    /// is consulted. The new row is a draft metadata projection — title
    /// is the constant "Generated image" (never the prompt), the id is
    /// daemon-minted `med-<32 lowercase hex>`, and no locator, byte,
    /// ref or receipt field reaches it; the asset↔receipt link lives
    /// only in the private `app_media_asset_origins` table.
    pub(crate) fn app_media_record_origin_in(
        tx: &WriteTxn<'_>,
        record: &app_capabilities::AppCapabilityRecord<'_>,
    ) -> Result<()> {
        if checked_image_origin(record)?.is_none() {
            return Ok(());
        }
        let (install_id, snapshot, snapshot_digest, approved_digest): (
            String,
            String,
            String,
            Option<String>,
        ) = tx.query_row(
            "SELECT install_id,snapshot,snapshot_digest,approved_digest
                 FROM app_runs WHERE id=?1",
            params![record.run],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let snapshot: Value = serde_json::from_str(&snapshot)
            .map_err(|_| Error::rejected("run snapshot is malformed"))?;
        if app_runs::material_digest(&snapshot) != snapshot_digest
            || approved_digest.as_deref() != Some(snapshot_digest.as_str())
        {
            return Err(Error::rejected(
                "run snapshot does not hash to its approved digest",
            ));
        }
        let creator = Creator::from_snapshot(&snapshot)?.stored();
        let at = now();
        let asset = MediaAsset {
            id: format!("med-{}", uuid::Uuid::new_v4().simple()),
            install_id,
            title: "Generated image".to_string(),
            kind: "image".to_string(),
            lifecycle: "draft".to_string(),
            revision: 1,
            creator,
            created: at,
            updated: at,
            source_asset_id: None,
        }
        .checked()?;
        tx.execute(
            "INSERT INTO app_media_assets(
                id,install_id,title,kind,lifecycle,revision,creator,created,updated)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                asset.id,
                asset.install_id,
                asset.title,
                asset.kind,
                asset.lifecycle,
                asset.revision,
                asset.creator,
                asset.created,
                asset.updated,
            ],
        )?;
        tx.execute(
            "INSERT INTO app_media_asset_origins(asset_id,receipt_id)
             VALUES(?1,?2)",
            params![asset.id, record.id],
        )?;
        if record.result.get("source_asset").is_some() {
            let malformed =
                || Error::rejected("claimed image lineage is malformed — refusing the receipt");
            let source = record
                .result
                .get("source_asset")
                .and_then(Value::as_object)
                .ok_or_else(malformed)?;
            if source.len() != 3
                || !source.contains_key("asset_id")
                || !source.contains_key("sha256")
                || !source.contains_key("ref")
            {
                return Err(malformed());
            }
            let source_id = source
                .get("asset_id")
                .and_then(Value::as_str)
                .ok_or_else(malformed)?;
            let source_sha = source
                .get("sha256")
                .and_then(Value::as_str)
                .ok_or_else(malformed)?;
            let source_ref = source
                .get("ref")
                .and_then(Value::as_str)
                .ok_or_else(malformed)?;
            let source_hex = canonical_sha256(source_sha).ok_or_else(malformed)?;
            let reference_ok = source_ref.split_once('.').is_some_and(|(job, digest)| {
                valid_media_job_id(job) && digest == source_hex && !source_ref.contains("://")
            });
            if !valid_id(source_id) || source_id == asset.id || !reference_ok {
                return Err(malformed());
            }
            let source_revision: i64 = tx
                .query_opt(
                    "SELECT revision FROM app_media_assets WHERE id=?1",
                    params![source_id],
                    |row| row.get(0),
                )?
                .ok_or_else(malformed)?;
            if source_revision <= 0 {
                return Err(malformed());
            }
            tx.execute(
                "INSERT INTO app_media_lineage(asset_id,source_asset_id,source_sha256)
                 VALUES(?1,?2,?3)",
                params![asset.id, source_id, source_sha],
            )?;
            let unchanged: i64 = tx.query_row(
                "SELECT revision FROM app_media_assets WHERE id=?1",
                params![source_id],
                |row| row.get(0),
            )?;
            if unchanged != source_revision {
                return Err(malformed());
            }
        }
        Ok(())
    }

    /// `app_media_publish`'s atomic accepted-intent step, run inside
    /// the caller's already-open sealed write tx so the replay check,
    /// the revision CAS and the receipt insert are one commit.
    ///
    /// Order is the contract's: an existing `request_id` row replays
    /// its stored result byte-for-byte on identical
    /// `(asset_id, expected_revision)` and refuses changed intent under
    /// it — before any asset row is read. A fresh id then loads the
    /// asset, refuses an absent row, a stale `expected_revision`
    /// (checked BEFORE lifecycle so a moved revision classifies as
    /// stale even on an already-published row), or a non-draft row,
    /// and only then runs the CAS — `WHERE revision = expected` keeps
    /// a concurrent mover honest — flips lifecycle, bumps revision by
    /// one and refreshes `updated`; every other column is untouched.
    /// The accepted result JSON is persisted in the SAME tx: a failed
    /// attempt rolls back together and never reserves its request id.
    /// `expected_revision`/`request_id`/`asset_id` are grammar-checked
    /// by the RPC layer before this runs; they are re-checked on the
    /// stored rows, never trusted from the request.
    /// CAD-1365: resolve the private provenance for `asset_id`'s
    /// retained original — fail closed at every hop, and never trust a
    /// request field or a bare id:
    ///
    /// - the catalog asset must exist and re-validate (id grammar,
    ///   bounded fields, closed creator tag);
    /// - `app_media_asset_origins` must link it to a receipt — an
    ///   unlinked legacy asset refuses;
    /// - `asset_material_in` re-proves the receipt end to end (result
    ///   JSON, derivative BLOB digest/bounds, material digest);
    /// - the result must be an eligible `media.generated.image` carrying
    ///   a closed `original_artifact` descriptor (schema 1, canonical
    ///   `job.<sha256>` ref agreeing with the job id and declared digest,
    ///   positive size, allowlisted image MIME);
    /// - the producing run must exist, its stored snapshot must hash to
    ///   `snapshot_digest` AND `approved_digest` must equal it (the
    ///   approved material), and `run.install_id` must equal the asset's
    ///   producing `install_id` — an inconsistent origin refuses;
    /// - the frozen snapshot's `capabilities` map must carry the
    ///   receipt's slot with a parseable binding proof — the frozen
    ///   slot/config/digest the daemon re-checks against the CURRENT
    ///   binding/connection at the producing install.
    ///
    /// No creator or mount-install partition applies here: the catalog
    /// is store-wide and the caller-side proof lives in the mount.
    /// CAD-1482: catalog revision plus the stored original digest, with no
    /// provider traffic. A missing asset, a stale revision or a digest that
    /// is not the retained original refuses. CAD-1508: a pin of the stored
    /// custody derivative names that digest and the original producer digest
    /// the pin must use.
    #[doc(hidden)]
    pub fn app_media_pin(
        &self,
        asset_id: &str,
        revision: i64,
        sha256: &str,
    ) -> Result<MediaOriginalProof> {
        let image = self.app_media_context_image(asset_id)?;
        if image.original.sha256 != sha256 {
            return Err(Error::rejected(media_pin_digest_refusal(
                sha256,
                &image.original.sha256,
                &image.digest,
            )));
        }
        if image.asset.revision != revision {
            return Err(Error::rejected(
                "media reference does not match the retained original",
            ));
        }
        Ok(image.original)
    }

    #[doc(hidden)]
    pub fn app_media_revision(&self, asset_id: &str) -> Result<i64> {
        self.read_tx(|conn| {
            conn.query_row(
                "SELECT revision FROM app_media_assets WHERE id=?1",
                params![asset_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::rejected("media asset is not in the workspace catalog"))
        })
    }

    /// The catalog child recorded for this run's receipt, not the newest
    /// child of the same source.
    #[doc(hidden)]
    pub fn app_media_lineage_for_run(&self, run_id: &str) -> Result<Option<Value>> {
        self.read_tx(|conn| {
            let row = conn
                .query_row(
                    "SELECT a.id, a.revision, l.source_asset_id, l.source_sha256
                     FROM app_capability_results r
                     JOIN app_media_asset_origins o ON o.receipt_id = r.id
                     JOIN app_media_assets a ON a.id = o.asset_id
                     LEFT JOIN app_media_lineage l ON l.asset_id = a.id
                     WHERE r.run_id=?1",
                    params![run_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, i64>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, Option<String>>(3)?,
                        ))
                    },
                )
                .optional()?;
            Ok(
                row.map(|(asset_id, revision, source_asset_id, source_sha256)| {
                    json!({
                        "asset_id": asset_id,
                        "revision": revision,
                        "source_asset_id": source_asset_id,
                        "source_sha256": source_sha256,
                    })
                }),
            )
        })
    }

    #[doc(hidden)]
    pub fn app_media_original(&self, asset_id: &str) -> Result<MediaOriginalProof> {
        self.app_media_context_image(asset_id)
            .map(|image| image.original)
    }

    /// One verified receipt read supplies the original pin and its retained
    /// display material. A custody derivative need not hash to the original:
    /// `asset_material_in` proves both through the immutable receipt instead.
    #[doc(hidden)]
    pub fn app_media_context_image(&self, asset_id: &str) -> Result<MediaContextImage> {
        self.read_tx(|conn| {
            let row: Option<MediaAsset> = conn.query_opt(
                "SELECT id,install_id,title,kind,lifecycle,revision,creator,created,updated
                 FROM app_media_assets WHERE id=?1",
                params![asset_id],
                row_media_asset,
            )?;
            let Some(row) = row else {
                return Err(Error::rejected(
                    "media asset is not in the workspace catalog",
                ));
            };
            let asset = row.checked()?;
            let receipt_id: Option<String> = conn.query_opt(
                "SELECT receipt_id FROM app_media_asset_origins WHERE asset_id=?1",
                params![asset.id],
                |r| r.get(0),
            )?;
            let Some(receipt_id) = receipt_id else {
                return Err(Error::rejected(
                    "media asset has no retained original provenance",
                ));
            };
            // Re-proves the receipt's material digest over result AND
            // derivative before a byte is trusted.
            let (mut receipt, derivative) =
                app_capabilities::asset_material_in(&conn, &receipt_id)?;
            let Value::String(material_digest) = receipt["asset"]["digest"].take() else {
                return Err(Error::rejected("retained image digest is malformed"));
            };
            let media_type = match receipt["asset"]["media_type"].as_str() {
                Some("image/png") => "image/png",
                Some("image/jpeg") => "image/jpeg",
                Some("image/webp") => "image/webp",
                _ => return Err(Error::rejected("retained image MIME is malformed")),
            };
            let result_text: String = conn.query_row(
                "SELECT result FROM app_capability_results WHERE id=?1",
                params![receipt_id],
                |r| r.get(0),
            )?;
            let result: Value = serde_json::from_str(&result_text)
                .map_err(|_| Error::rejected("media origin receipt is malformed"))?;
            let run_id = receipt["run_id"]
                .as_str()
                .ok_or_else(|| Error::rejected("media origin receipt is malformed"))?;
            let slot = receipt["slot"]
                .as_str()
                .ok_or_else(|| Error::rejected("media origin receipt is malformed"))?;
            // The same closed descriptor checks `app_media_record_origin_in`
            // enforced at write — a malformed stored record refuses, it is
            // never reinterpreted.
            let descriptor: OriginalDescriptor =
                serde_json::from_value(result["original_artifact"].clone()).map_err(|_| {
                    Error::rejected("media original provenance descriptor is malformed")
                })?;
            let digest = canonical_sha256(&descriptor.sha256)
                .ok_or_else(|| Error::rejected("media original digest is malformed"))?;
            let Some((ref_job, ref_digest)) = descriptor.reference.split_once('.') else {
                return Err(Error::rejected("media original ref is malformed"));
            };
            let job_id = result["job_id"].as_str().unwrap_or_default();
            if result["kind"] != "media.generated.image"
                || descriptor.schema != 1
                || descriptor.bytes == 0
                || descriptor.reference.is_empty()
                || descriptor.reference.len() > ORIGINAL_REF_MAX
                || descriptor.reference.chars().any(char::is_control)
                || !matches!(
                    descriptor.media_type.as_str(),
                    "image/png" | "image/jpeg" | "image/webp"
                )
                || !valid_media_job_id(job_id)
                || ref_job != job_id
                || ref_digest != digest
                || descriptor.reference != format!("{job_id}.{digest}")
            {
                return Err(Error::rejected(
                    "media original provenance descriptor is malformed",
                ));
            }
            let run = Self::app_run_show_in(&conn, run_id)?;
            if run["install_id"] != asset.install_id {
                return Err(Error::rejected(
                    "media asset origin does not match its producing run",
                ));
            }
            if app_runs::material_digest(&run["snapshot"]) != run["snapshot_digest"]
                || run["approved_digest"] != run["snapshot_digest"]
            {
                return Err(Error::rejected(
                    "media origin run has no approved immutable snapshot",
                ));
            }
            let frozen = &run["snapshot"]["capabilities"][slot];
            if frozen.is_null() {
                return Err(Error::rejected(
                    "media origin run froze no binding for its producing slot",
                ));
            }
            let binding: crate::store::app_bindings::BindingProof =
                serde_json::from_value(frozen.clone())
                    .map_err(|_| Error::rejected("media origin capability binding is malformed"))?;
            Ok(MediaContextImage {
                original: MediaOriginalProof {
                    install_id: asset.install_id.clone(),
                    context_id: run["context_id"].as_str().map(str::to_string),
                    slot: slot.to_string(),
                    proof: binding,
                    reference: descriptor.reference,
                    sha256: descriptor.sha256,
                    bytes: descriptor.bytes,
                    media_type: descriptor.media_type,
                },
                asset,
                media_type,
                bytes: derivative,
                digest: material_digest,
            })
        })
    }

    /// Sealed-write-tx entry for `app_media_publish`: opens the store's
    /// own write tx (closure latch + lease fence re-checked inside the
    /// conn lock) and runs [`Self::app_media_publish_in`].
    #[doc(hidden)]
    pub fn app_media_publish(
        &self,
        asset_id: &str,
        expected_revision: i64,
        request_id: &str,
        now: f64,
    ) -> Result<Value> {
        self.write_tx(|tx| {
            Self::app_media_publish_in(tx, asset_id, expected_revision, request_id, now)
        })
    }

    pub(crate) fn app_media_publish_in(
        tx: &WriteTxn<'_>,
        asset_id: &str,
        expected_revision: i64,
        request_id: &str,
        now: f64,
    ) -> Result<Value> {
        if let Some((terms_asset, terms_revision, result)) = tx.query_opt(
            "SELECT asset_id,expected_revision,result
             FROM app_media_publish_requests WHERE request_id=?1",
            params![request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )? {
            let terms_asset: String = terms_asset;
            let terms_revision: i64 = terms_revision;
            let result: String = result;
            if terms_asset != asset_id || terms_revision != expected_revision {
                return Err(Error::rejected(
                    "media publish request id was accepted under different \
                     intent — reuse with changed terms is refused",
                ));
            }
            return serde_json::from_str(&result).map_err(|_| {
                Error::rejected("a stored media publish receipt is malformed — refusing it")
            });
        }
        let Some(row) = tx.query_opt(
            "SELECT id,install_id,title,kind,lifecycle,revision,creator,created,updated
             FROM app_media_assets WHERE id=?1",
            params![asset_id],
            row_media_asset,
        )?
        else {
            return Err(Error::rejected(
                "media asset is not in the workspace catalog",
            ));
        };
        let row = row.checked()?;
        if row.revision != expected_revision {
            return Err(Error::rejected(format!(
                "media asset revision moved — expected {expected_revision}, \
                 catalog holds {}",
                row.revision
            )));
        }
        if row.lifecycle != "draft" {
            return Err(Error::rejected(
                "media asset is not a draft — only a draft publishes",
            ));
        }
        let revision = expected_revision
            .checked_add(1)
            .ok_or_else(|| Error::rejected("media asset revision cannot advance"))?;
        let moved = tx.execute(
            "UPDATE app_media_assets
             SET lifecycle='published', revision=?2, updated=?3
             WHERE id=?1 AND revision=?4 AND lifecycle='draft'",
            params![asset_id, revision, now, expected_revision],
        )?;
        if moved != 1 {
            return Err(Error::rejected(
                "media asset revision moved during publish — retry refused",
            ));
        }
        let published = MediaAsset {
            lifecycle: "published".to_string(),
            revision,
            updated: now,
            ..row
        };
        let result = json!({
            "asset": published.projection(),
            "receipt": {
                "request_id": request_id,
                "asset_id": asset_id,
                "expected_revision": expected_revision,
                "revision": revision,
                "lifecycle": "published",
            }
        });
        tx.execute(
            "INSERT INTO app_media_publish_requests(
                request_id,asset_id,expected_revision,result,created)
             VALUES(?1,?2,?3,?4,?5)",
            params![
                request_id,
                asset_id,
                expected_revision,
                result.to_string(),
                now
            ],
        )?;
        Ok(result)
    }
}
