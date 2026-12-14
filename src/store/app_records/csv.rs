use super::super::StoreConn;
use super::super::*;
use super::profile::{
    display_name_valid, email_shape_valid, phone_shape_valid, source_shape_valid, tag_valid,
    CustomerProfile,
};
use super::{RecordStore, RECORD_LIMIT};
use crate::store::app_runs::material_digest;
use rusqlite::{params, OptionalExtension};
use serde_json::Value;
use uuid::Uuid;

/// A SQLite constraint violation is a lost claim/confirm race, never a
/// crash. Callers map it to the bounded already-used/already-claimed
/// refusal — same classifier as `app_content::is_claim_conflict`, kept
/// local so the record store does not reach across store modules.
/// CAD-1014: the canonical digest of a CSV `decisions` array that the
/// host-bound confirm receipt binds. Both the operator's
/// `app_record_csv_confirm` mint and the assistant import's redeem
/// compute it over the SAME normalized JSON — `[{row, action,
/// expected_revision?}]` — so a confirmed plan can never drift from what
/// the assistant applies. Absent/empty decisions digest `[]`.
pub fn csv_decisions_digest(decisions: &Value) -> Result<String> {
    let list = match decisions {
        Value::Null => Vec::new(),
        Value::Array(items) => items.clone(),
        _ => {
            return Err(Error::rejected(
                "customer CSV decisions digest source must be an array",
            ))
        }
    };
    let mut normalized = Vec::with_capacity(list.len());
    for item in &list {
        let fields = item
            .as_object()
            .ok_or_else(|| Error::rejected("customer CSV decision must be an object"))?;
        let row = fields
            .get("row")
            .and_then(Value::as_i64)
            .ok_or_else(|| Error::rejected("customer CSV decision needs a numeric row"))?;
        let action = fields
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::rejected("customer CSV decision needs an action"))?;
        let mut entry = json!({"row": row, "action": action});
        if let Some(rev) = fields.get("expected_revision").and_then(Value::as_i64) {
            entry["expected_revision"] = json!(rev);
        }
        normalized.push(entry);
    }
    Ok(material_digest(&Value::Array(normalized)))
}

fn record_claim_conflict(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(error, _)
            if error.code == rusqlite::ffi::ErrorCode::ConstraintViolation
    )
}

/// Split planned creates against the context's remaining capacity
/// (CAD-1172): `live` rows already hold room, the first `accepted`
/// creates fit and every later one is refused. Pure so the rule is
/// testable without building a full context.
pub(crate) fn capacity_split(live: i64, creates: i64) -> (i64, i64) {
    let room = (RECORD_LIMIT - live).max(0);
    let accepted = creates.min(room);
    (accepted, creates - accepted)
}

/// Map a per-row refusal to its operator-visible reason (CAD-1172: a
/// context's ceiling names itself, never the generic bucket).
pub(crate) fn refusal_reason(text: &str) -> &'static str {
    if text.contains("stale") {
        "stale revision"
    } else if text.contains("another record") {
        "duplicate email"
    } else if text.contains("already holds") {
        "record conflict"
    } else if text.contains("record limit") {
        "context record limit reached"
    } else {
        "record refused"
    }
}

/// CAD-779 CSV preview/import over the installation record file.
///
/// Preview parses bounded CSV text into per-row create/update/skip
/// decisions without mutating anything; the returned preview token
/// binds the exact bytes. Import reserves the operator request id as
/// a pending receipt before any row mutates, applies each row in its
/// own expected-revision transaction, then completes the receipt with
/// the per-row outcome — so a receipt failure can never leave rows
/// behind, and retries replay the stored receipt. A pending receipt
/// means a sibling is applying: same bytes wait for completion via
/// retry, different bytes refuse at once. Recovery after a stuck
/// pending row is a fresh request id, whose re-plan converges on
/// skips for already-applied rows. Consent is never inferred: absent
/// consent cells arrive as unknown. Row refusals name a code, never
/// the cell.
pub const CSV_TEXT_BYTES: usize = 256 * 1024;
pub const CSV_ROWS_MAX: usize = 500;
const CSV_COLUMNS: &[&str] = &[
    "record_id",
    "display_name",
    "email",
    "phone",
    "tags",
    "source",
    "consent_email",
    "consent_sms",
    "expected_revision",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CsvAction {
    Create,
    Update,
    Skip,
}

#[derive(Clone, Debug)]
pub struct CsvDecision {
    pub row: i64,
    pub action: CsvAction,
    pub expected_revision: Option<i64>,
}

struct PlanRow {
    number: i64,
    record_id: String,
    profile: Option<CustomerProfile>,
    expected_revision: Option<i64>,
    current_revision: Option<i64>,
    decision: &'static str,
    errors: Vec<&'static str>,
    reason: Option<&'static str>,
    duplicate_of: Option<String>,
}

/// Strict field splitter: commas separate, double quotes group with
/// `""` escapes, lines end at `\n` or `\r\n`. Anything else —
/// lone carriage returns, control bytes, unterminated quotes,
/// trailing content after a closing quote — refuses the whole file
/// as corrupt. No cell value ever enters the refusal.
fn csv_cells(text: &str) -> Result<Vec<Vec<String>>> {
    const CORRUPT: &str = "customer CSV is corrupt";
    if text
        .bytes()
        .any(|b| b == 0 || (b.is_ascii_control() && !matches!(b, b'\n' | b'\r' | b'\t')))
    {
        return Err(Error::rejected(CORRUPT));
    }
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut closed = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                    closed = true;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() && !closed => {
                in_quotes = true;
            }
            ',' => {
                record.push(std::mem::take(&mut field));
                closed = false;
            }
            '\n' => {
                record.push(std::mem::take(&mut field));
                closed = false;
                rows.push(std::mem::take(&mut record));
            }
            '\r' => {
                if chars.next() != Some('\n') {
                    return Err(Error::rejected(CORRUPT));
                }
                record.push(std::mem::take(&mut field));
                closed = false;
                rows.push(std::mem::take(&mut record));
            }
            _ => {
                if closed {
                    return Err(Error::rejected(CORRUPT));
                }
                field.push(c);
            }
        }
    }
    if in_quotes {
        return Err(Error::rejected(CORRUPT));
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        rows.push(record);
    }
    if rows.is_empty() {
        return Err(Error::rejected("customer CSV is empty"));
    }
    Ok(rows)
}

/// Classify a refused profile from its cells without echoing them.
/// Every code is a fixed string; predicates mirror `validate`.
fn classify_profile_cells(
    display: &str,
    email: &str,
    phone: &str,
    tags: &str,
    source: &str,
    consent_email: &str,
    consent_sms: &str,
) -> &'static str {
    if !display_name_valid(display) {
        return "invalid display name";
    }
    if !email.is_empty() && !email_shape_valid(email) {
        return "invalid email";
    }
    if !phone.is_empty() && !phone_shape_valid(phone) {
        return "invalid phone";
    }
    if !tags.is_empty()
        && (tags.split(';').any(|tag| !tag_valid(tag)) || tags.split(';').count() > 16)
    {
        return "invalid tags";
    }
    if !source.is_empty() && !source_shape_valid(source) {
        return "invalid source";
    }
    for cell in [consent_email, consent_sms] {
        if !cell.is_empty() && !matches!(cell, "granted" | "denied" | "unknown") {
            return "invalid consent";
        }
    }
    "invalid profile"
}

fn plan_row_json(row: &PlanRow) -> Value {
    let mut receipt = json!({
        "row": row.number,
        "record_id": row.record_id,
        "decision": row.decision,
        "expected_revision": row.expected_revision,
        "current_revision": row.current_revision,
        "profile": row.profile.as_ref().map(|profile| serde_json::to_value(profile).unwrap_or(Value::Null)).unwrap_or(Value::Null),
        "errors": row.errors,
        "reason": row.reason,
    });
    // A row with no duplicate candidate carries no duplicate key at
    // all: absence — not null — is the isolation proof's signal.
    if let Some(other) = &row.duplicate_of {
        receipt["duplicate_of"] = Value::String(other.clone());
    }
    receipt
}

/// A stored CSV import receipt row — context, byte token, stored
/// result JSON, state and the confirmed decisions digest (CAD-1014).
struct CsvReceipt {
    context_id: String,
    preview_token: String,
    result: String,
    state: String,
    decisions_digest: String,
}

impl RecordStore {
    /// Normalized-email conflict check inside an open write
    /// transaction: any OTHER live row in this context holding the
    /// profile's lowered address refuses the write. The caller holds
    /// an IMMEDIATE transaction, so a sibling writer blocks on the
    /// write lock and commits first — then this read sees it.
    pub(super) fn email_conflict_in(
        tx: &impl StoreConn,
        context: &str,
        record_id: &str,
        profile: &CustomerProfile,
    ) -> Result<()> {
        let Some(address) = profile.email.as_deref().map(str::to_lowercase) else {
            return Ok(());
        };
        let found = tx
            .query_vec(
                "SELECT id,body FROM app_records WHERE context_id=?",
                [context],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(|e| Error::internal(e.to_string()))?;
        for (id, body) in found {
            if id == record_id {
                continue;
            }
            let stored: Value = serde_json::from_str(&body).map_err(|_| {
                Error::internal(
                    "record profile is corrupt; restore the installation backup after inspection",
                )
            })?;
            let stored = CustomerProfile::parse(&stored).map_err(|_| {
                Error::internal(
                    "record profile is corrupt; restore the installation backup after inspection",
                )
            })?;
            let held = stored.email.as_deref().map(str::to_lowercase);
            if held.as_deref() == Some(address.as_str()) {
                return Err(Error::rejected(
                    "record email is already used by another record",
                ));
            }
        }
        Ok(())
    }

    fn import_receipt_in(conn: &impl StoreConn, request_id: &str) -> Result<Option<CsvReceipt>> {
        conn.query_row(
            "SELECT context_id,preview_token,result,state,decisions_digest FROM app_record_csv_imports WHERE request_id=?",
            [request_id],
            |r| {
                Ok(CsvReceipt {
                    context_id: r.get(0)?,
                    preview_token: r.get(1)?,
                    result: r.get(2)?,
                    state: r.get(3)?,
                    decisions_digest: r.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|e| Error::internal(e.to_string()))
    }

    /// Settle a request id against its stored receipt: a completed
    /// receipt with matching bytes AND decisions digest replays
    /// verbatim; a pending row with matching bytes means a sibling is
    /// applying now, so refuse and let the caller retry into the
    /// completed receipt — rows are never applied twice under one id.
    /// Any id reuse behind different bytes or a different confirmed
    /// decision set refuses before a single row mutates. `decisions`
    /// here is the digest the confirm bound (CAD-1014): '' for a
    /// receipt written before that column, which only matches a call
    /// carrying the same empty digest (the operator's direct path).
    fn replay_or_refuse(
        stored: CsvReceipt,
        context: &str,
        preview_token: &str,
        decisions_digest: &str,
    ) -> Result<Value> {
        if stored.context_id == context
            && stored.preview_token == preview_token
            && stored.decisions_digest == decisions_digest
        {
            if stored.state.as_str() == "complete" {
                let mut result: Value = serde_json::from_str(&stored.result)
                    .map_err(|_| Error::rejected("customer CSV receipt is unavailable"))?;
                result["replayed"] = Value::Bool(true);
                return Ok(result);
            }
            return Err(Error::rejected(
                "customer CSV import is already in progress",
            ));
        }
        Err(Error::rejected("customer CSV request id is already used"))
    }

    /// Parse bounded CSV text into a bound preview token plus one
    /// planned row per data line. Reads the context's live rows for
    /// duplicate and revision comparison; writes nothing.
    fn plan_csv_in(
        &self,
        conn: &impl StoreConn,
        context: &str,
        csv_text: &str,
    ) -> Result<(String, Vec<PlanRow>)> {
        if csv_text.is_empty() {
            return Err(Error::rejected("customer CSV is empty"));
        }
        if csv_text.len() > CSV_TEXT_BYTES {
            return Err(Error::rejected("customer CSV exceeds its size bound"));
        }
        let table = csv_cells(csv_text)?;
        let header = &table[0];
        if header.len() > 16 {
            return Err(Error::rejected("customer CSV has unsupported columns"));
        }
        for name in header {
            if !CSV_COLUMNS.contains(&name.as_str()) {
                return Err(Error::rejected("customer CSV has unsupported columns"));
            }
        }
        {
            let mut sorted = header.clone();
            sorted.sort();
            sorted.dedup();
            if sorted.len() != header.len() {
                return Err(Error::rejected("customer CSV has duplicate columns"));
            }
        }
        if !header.iter().any(|name| name == "display_name") {
            return Err(Error::rejected(
                "customer CSV requires a display name column",
            ));
        }
        let index = |column: &str| header.iter().position(|name| name == column);
        let mut data: Vec<(i64, Vec<String>)> = Vec::new();
        for fields in table.iter().skip(1) {
            if fields.iter().all(|field| field.is_empty()) {
                continue;
            }
            data.push((data.len() as i64 + 1, fields.clone()));
        }
        if data.len() > CSV_ROWS_MAX {
            return Err(Error::rejected("customer CSV exceeds its row bound"));
        }
        // Cell-level parse first; every refusal below is a fixed code.
        struct Raw {
            number: i64,
            record_id: String,
            display: String,
            email: String,
            phone: String,
            tags: String,
            source: String,
            consent_email: String,
            consent_sms: String,
            sms_column: bool,
            expected_revision: Option<i64>,
            errors: Vec<&'static str>,
        }
        let cell = |fields: &[String], column: &str| -> String {
            index(column)
                .and_then(|at| fields.get(at))
                .cloned()
                .unwrap_or_default()
        };
        let mut raws: Vec<Raw> = Vec::with_capacity(data.len());
        for (number, fields) in &data {
            let mut errors: Vec<&'static str> = Vec::new();
            let record_id = cell(fields, "record_id");
            if fields.len() != header.len() {
                errors.push("column count");
            }
            if record_id.is_empty() {
                // Blank IDs are refused, never derived: a
                // deterministic per-file id would collide across
                // installations reusing the same import.
                errors.push("record id");
            } else if crate::proto::identifier(&record_id, "record ID").is_err() {
                errors.push("record id");
            }
            let revision_cell = cell(fields, "expected_revision");
            let expected_revision = if revision_cell.is_empty() {
                None
            } else {
                match revision_cell.parse::<i64>() {
                    Ok(revision) if revision > 0 => Some(revision),
                    _ => {
                        errors.push("expected revision");
                        None
                    }
                }
            };
            raws.push(Raw {
                number: *number,
                record_id,
                display: cell(fields, "display_name"),
                email: cell(fields, "email"),
                phone: cell(fields, "phone"),
                tags: cell(fields, "tags"),
                source: cell(fields, "source"),
                consent_email: cell(fields, "consent_email"),
                consent_sms: cell(fields, "consent_sms"),
                sms_column: index("consent_sms").is_some(),
                expected_revision,
                errors,
            });
        }
        // Profile shape next, from cells — never echoed.
        let mut profiles: Vec<Option<CustomerProfile>> = Vec::with_capacity(raws.len());
        for raw in &raws {
            if !raw.errors.is_empty() {
                profiles.push(None);
                continue;
            }
            let tags: Vec<String> = if raw.tags.is_empty() {
                Vec::new()
            } else {
                raw.tags.split(';').map(str::to_string).collect()
            };
            let consent_email = if raw.consent_email.is_empty() {
                // Consent is never inferred from import: an absent
                // cell arrives as unknown, never granted.
                "unknown"
            } else {
                raw.consent_email.as_str()
            };
            let mut consent = json!({"email": consent_email});
            if raw.sms_column {
                consent["sms"] = Value::String(if raw.consent_sms.is_empty() {
                    "unknown".to_string()
                } else {
                    raw.consent_sms.clone()
                });
            }
            let mut body =
                json!({"schema": 1, "display_name": raw.display, "tags": tags, "consent": consent});
            if !raw.email.is_empty() {
                body["email"] = Value::String(raw.email.clone());
            }
            if !raw.phone.is_empty() {
                body["phone"] = Value::String(raw.phone.clone());
            }
            if !raw.source.is_empty() {
                body["source"] = Value::String(raw.source.clone());
            }
            match CustomerProfile::parse(&body) {
                Ok(profile) => profiles.push(Some(profile)),
                Err(_) => profiles.push(None),
            }
        }
        // Within-file duplicates error every row sharing the key.
        let mut id_counts: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        let mut email_counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for (at, raw) in raws.iter().enumerate() {
            if raw.errors.contains(&"record id") {
                continue;
            }
            if profiles[at].is_some() {
                *id_counts.entry(raw.record_id.as_str()).or_insert(0) += 1;
            }
            if !raw.email.is_empty() {
                *email_counts.entry(raw.email.to_lowercase()).or_insert(0) += 1;
            }
        }
        // Live rows for duplicate and revision comparison.
        let mut by_id: std::collections::HashMap<String, (i64, String)> =
            std::collections::HashMap::new();
        let mut by_email: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        {
            let found = conn
                .query_vec(
                    "SELECT id,revision,body_digest,body FROM app_records WHERE context_id=?",
                    [context],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            for (id, revision, digest, body) in found {
                let email = serde_json::from_str::<Value>(&body).ok().and_then(|value| {
                    value
                        .get("email")
                        .and_then(Value::as_str)
                        .map(str::to_lowercase)
                });
                if let Some(address) = email {
                    by_email.entry(address).or_insert_with(|| id.clone());
                }
                by_id.insert(id, (revision, digest));
            }
        }
        let mut plan: Vec<PlanRow> = Vec::with_capacity(raws.len());
        for (at, raw) in raws.iter().enumerate() {
            let mut errors = raw.errors.clone();
            let mut duplicate_of: Option<String> = None;
            if errors.is_empty() && profiles[at].is_none() {
                errors.push(classify_profile_cells(
                    &raw.display,
                    &raw.email,
                    &raw.phone,
                    &raw.tags,
                    &raw.source,
                    &raw.consent_email,
                    &raw.consent_sms,
                ));
            }
            if errors.is_empty()
                && id_counts
                    .get(raw.record_id.as_str())
                    .is_some_and(|count| *count > 1)
            {
                errors.push("duplicate record");
            }
            if errors.is_empty()
                && !raw.email.is_empty()
                && email_counts
                    .get(&raw.email.to_lowercase())
                    .is_some_and(|count| *count > 1)
            {
                errors.push("duplicate email");
            }
            let mut decision = "error";
            let mut reason: Option<&'static str> = None;
            let mut current_revision: Option<i64> = None;
            if errors.is_empty() {
                let profile = profiles[at]
                    .as_ref()
                    .ok_or_else(|| Error::internal("customer CSV plan diverged"))?;
                match by_id.get(&raw.record_id) {
                    Some((revision, digest)) => {
                        current_revision = Some(*revision);
                        let fresh = profile.digest(&self.install_id, context)?;
                        if fresh == *digest {
                            decision = "skip";
                            reason = Some("already current");
                        } else if raw.expected_revision.is_none() {
                            // The operator must name the revision they
                            // saw: a changed row never updates blind.
                            decision = "needs_revision";
                            reason = Some("missing expected revision");
                        } else {
                            // Revision match is advisory here; the
                            // import re-checks CAS live at apply time.
                            decision = "update";
                        }
                    }
                    None => {
                        if !raw.email.is_empty() {
                            if let Some(other) = by_email.get(&raw.email.to_lowercase()) {
                                // Never auto-merge: a new id behind a
                                // known address waits for the operator.
                                errors.push("duplicate email");
                                duplicate_of = Some(other.clone());
                            }
                        }
                        if errors.is_empty() {
                            decision = "create";
                        }
                    }
                }
            }
            plan.push(PlanRow {
                number: raw.number,
                record_id: raw.record_id.clone(),
                profile: if errors.is_empty() {
                    profiles[at].clone()
                } else {
                    None
                },
                expected_revision: raw.expected_revision,
                current_revision,
                decision,
                errors,
                reason,
                duplicate_of,
            });
        }
        // CAD-1172: the preview tells the truth about the context's
        // remaining capacity. Creates beyond it are marked here, so an
        // operator never commits bytes that could not apply, and the
        // reason names the ceiling instead of a generic refusal.
        let creates = plan.iter().filter(|row| row.decision == "create").count() as i64;
        let (mut room, _) = capacity_split(by_id.len() as i64, creates);
        for row in plan.iter_mut() {
            if row.decision != "create" {
                continue;
            }
            if room > 0 {
                room -= 1;
            } else {
                row.decision = "error";
                row.errors.push("context record limit");
                row.reason = Some("context record limit");
            }
        }
        let token = material_digest(
            &json!({"domain":"cadence-app-record-csv-preview-v1","install_id":self.install_id,"context_id":context,"csv":csv_text}),
        );
        Ok((token, plan))
    }

    /// Read-only plan of bounded CSV text: per-row decisions plus the
    /// preview token that binds the exact bytes. Writes nothing.
    pub fn app_record_csv_preview(&self, context: &str, csv_text: &str) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        let conn = self.conn();
        let (token, plan) = self.plan_csv_in(&conn, context, csv_text)?;
        let mut create = 0;
        let mut update = 0;
        let mut skip = 0;
        let mut needs_revision = 0;
        let mut error = 0;
        for row in &plan {
            match row.decision {
                "create" => create += 1,
                "update" => update += 1,
                "skip" => skip += 1,
                "needs_revision" => needs_revision += 1,
                _ => error += 1,
            }
        }
        Ok(json!({
            "preview_token": token,
            "row_count": plan.len(),
            "summary": {"create": create, "update": update, "skip": skip, "needs_revision": needs_revision, "error": error},
            "rows": plan.iter().map(plan_row_json).collect::<Vec<_>>(),
        }))
    }

    /// Whether a completed CSV import receipt already exists for
    /// `(context, request_id)` — read-only. The assistant redeem uses
    /// this to let an identical replay (same request id + bytes)
    /// short-circuit to the stored receipt WITHOUT spending a fresh
    /// confirm nonce; a new request id still needs the operator's
    /// confirm.
    pub fn app_record_csv_receipt_exists(
        &self,
        context: &str,
        request_id: &str,
        preview_token: &str,
        decisions_digest: &str,
    ) -> Result<bool> {
        crate::proto::identifier(context, "context ID")?;
        let conn = self.conn();
        Ok(match Self::import_receipt_in(&conn, request_id)? {
            Some(stored) => {
                stored.context_id == context
                    && stored.preview_token == preview_token
                    && stored.decisions_digest == decisions_digest
                    && stored.state == "complete"
            }
            None => false,
        })
    }

    /// Explicit import of a previewed CSV. The token must bind these
    /// exact bytes; `request_id` is reserved as a pending receipt before
    /// any row mutates. A repeat with the same bytes replays the stored
    /// receipt; a pending same-bytes sibling refuses as in progress so
    /// the caller retries into completion; a reused id behind different
    /// bytes refuses before any row mutates. Each row commits in its own
    /// transaction, so malformed rows and stale writes can never lose an
    /// existing record; the completed per-row receipt is the recoverable
    /// record.
    /// `confirm`: when `Some((nonce, decisions_digest))` (the delegated
    /// assistant import, CAD-1014) the operator's one-use confirm receipt
    /// is spent atomically inside the SAME transaction that reserves the
    /// pending receipt — a crash can never burn the confirm without a
    /// pending receipt to retry into, and the reserve+spend are
    /// all-or-nothing. `None` is the operator's own direct import (no
    /// confirm needed — the operator IS the authority).
    pub fn app_record_csv_import(
        &self,
        context: &str,
        csv_text: &str,
        preview_token: &str,
        request_id: &str,
        decisions: Option<Vec<CsvDecision>>,
        confirm: Option<(&str, &str)>,
    ) -> Result<Value> {
        self.app_record_csv_import_as(
            context,
            csv_text,
            preview_token,
            request_id,
            decisions,
            confirm,
            None,
        )
    }

    /// [`Self::app_record_csv_import`] carrying the verified human behind
    /// an owner import (CAD-1374). `human` lands on the import receipt and
    /// every row revision the import applies.
    #[allow(clippy::too_many_arguments)]
    pub fn app_record_csv_import_as(
        &self,
        context: &str,
        csv_text: &str,
        preview_token: &str,
        request_id: &str,
        decisions: Option<Vec<CsvDecision>>,
        confirm: Option<(&str, &str)>,
        human: Option<&Value>,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request_id, "request ID")?;
        if preview_token.len() > 128 || !preview_token.starts_with("sha256:") {
            return Err(Error::rejected(
                "customer CSV preview token is out of bounds",
            ));
        }
        // The digest the confirm bound (assistant path) or the canonical
        // decisions digest the receipt pins (every path): a replay must
        // match byte token AND this digest, so a changed decision set
        // under a stored request id refuses instead of silently
        // replaying a different plan.
        let decisions_digest = match &confirm {
            Some((_, d)) => d.to_string(),
            None => csv_decisions_digest(
                &serde_json::to_value(
                    decisions
                        .clone()
                        .unwrap_or_default()
                        .iter()
                        .map(|d| {
                            let mut o = json!({"row": d.row, "action": match d.action {
                                CsvAction::Create => "create",
                                CsvAction::Update => "update",
                                CsvAction::Skip => "skip",
                            }});
                            if let Some(rev) = d.expected_revision {
                                o["expected_revision"] = json!(rev);
                            }
                            o
                        })
                        .collect::<Vec<_>>(),
                )
                .unwrap_or_default(),
            )?,
        };
        let ordered: Vec<CsvDecision> = match decisions {
            None => Vec::new(),
            Some(list) => {
                if list.len() > CSV_ROWS_MAX {
                    return Err(Error::rejected("customer CSV decisions exceed their bound"));
                }
                let mut seen = std::collections::HashSet::new();
                for item in &list {
                    if item.row < 1 {
                        return Err(Error::rejected(
                            "customer CSV decision rows must be positive",
                        ));
                    }
                    if item.expected_revision.is_some_and(|revision| revision < 1) {
                        return Err(Error::rejected("expected record revision must be positive"));
                    }
                    if !seen.insert(item.row) {
                        return Err(Error::rejected("customer CSV decision rows must be unique"));
                    }
                }
                list
            }
        };
        // A known request id settles against its stored receipt
        // before anything is planned or mutated — the replay binds the
        // confirmed decisions digest as well as bytes+context.
        {
            let conn = self.conn();
            if let Some(stored) = Self::import_receipt_in(&conn, request_id)? {
                return Self::replay_or_refuse(stored, context, preview_token, &decisions_digest);
            }
        }
        let (token, plan) = {
            let conn = self.conn();
            self.plan_csv_in(&conn, context, csv_text)?
        };
        if token != preview_token {
            return Err(Error::rejected(
                "customer CSV preview is stale; preview again",
            ));
        }
        for item in &ordered {
            if (item.row as usize) > plan.len() {
                return Err(Error::rejected(
                    "customer CSV decision targets an unknown row",
                ));
            }
        }
        enum Apply {
            Create(CustomerProfile),
            Update(CustomerProfile, i64),
            Skip(&'static str),
        }
        let planned = |row: &PlanRow| -> Result<CustomerProfile> {
            row.profile
                .clone()
                .ok_or_else(|| Error::internal("customer CSV plan diverged"))
        };
        let by_row: std::collections::HashMap<i64, &CsvDecision> =
            ordered.iter().map(|item| (item.row, item)).collect();
        let mut applies: Vec<Apply> = Vec::with_capacity(plan.len());
        for row in &plan {
            let apply = match by_row.get(&row.number) {
                None => match row.decision {
                    "create" => Apply::Create(planned(row)?),
                    "update" => Apply::Update(
                        planned(row)?,
                        row.expected_revision
                            .ok_or_else(|| Error::internal("customer CSV plan diverged"))?,
                    ),
                    _ if row.decision == "error" => Apply::Skip(row.reason.unwrap_or("row error")),
                    _ => Apply::Skip(row.reason.unwrap_or("skipped")),
                },
                Some(item) => {
                    if row.decision == "error" {
                        return Err(Error::rejected(
                            "customer CSV decision targets an error row",
                        ));
                    }
                    match item.action {
                        CsvAction::Skip => Apply::Skip("operator skipped"),
                        CsvAction::Create => {
                            if row.decision != "create" {
                                return Err(Error::rejected(
                                    "customer CSV decision does not match the preview plan",
                                ));
                            }
                            Apply::Create(planned(row)?)
                        }
                        CsvAction::Update => {
                            if row.decision != "update" && row.decision != "needs_revision" {
                                return Err(Error::rejected(
                                    "customer CSV decision does not match the preview plan",
                                ));
                            }
                            let revision = item
                                .expected_revision
                                .or(row.expected_revision)
                                .ok_or_else(|| {
                                    Error::rejected(
                                        "customer CSV update needs an expected revision",
                                    )
                                })?;
                            Apply::Update(planned(row)?, revision)
                        }
                    }
                }
            };
            applies.push(apply);
        }
        // Validate every decision before reserving the id: a malformed
        // request must not leave a pending receipt that blocks a retry.
        // Then reserve before any row mutates. For the assistant path the
        // operator's confirm receipt is spent in THIS transaction — the
        // spend and the pending-reservation are all-or-nothing, so a
        // crash can never burn the confirm without leaving a pending
        // receipt the identical retry completes.
        {
            let conn = self.conn();
            let tx = rusqlite::Transaction::new_unchecked(
                &conn,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(|e| Error::internal(e.to_string()))?;
            // Spend the operator's confirm for a delegated import: the
            // nonce must match an open row bound to THIS byte token,
            // request id and decisions digest, then be consumed here.
            if let Some((nonce, decisions_digest)) = confirm {
                let found: Option<String> = tx
                    .query_row(
                        "SELECT state FROM app_csv_confirms WHERE context_id=? AND request_id=? AND preview_token=? AND decisions_digest=? AND nonce=?",
                        params![context, request_id, preview_token, decisions_digest, nonce],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| Error::internal(e.to_string()))?;
                match found.as_deref() {
                    Some("open") => {}
                    Some(_) => {
                        return Err(Error::rejected("customer CSV confirm is already spent"));
                    }
                    None => {
                        return Err(Error::rejected(
                            "customer CSV import needs the operator's confirm of this exact previewed plan",
                        ));
                    }
                }
            }
            match tx.execute(
                "INSERT INTO app_record_csv_imports(request_id,context_id,preview_token,result,decisions_digest,state,at,human) VALUES(?,?,?,?,?,?,?,?)",
                params![request_id, context, token, "", decisions_digest, "pending", now(), human.map(Value::to_string)],
            ) {
                Ok(_) => {}
                Err(_) => match Self::import_receipt_in(&tx, request_id)? {
                    Some(winner)
                        if winner.context_id == context && winner.preview_token == preview_token =>
                    {
                        drop(tx);
                        return Self::replay_or_refuse(winner, context, preview_token, &decisions_digest);
                    }
                    Some(_) => {
                        return Err(Error::rejected(
                            "customer CSV request id is already used",
                        ));
                    }
                    None => {
                        return Err(Error::internal("customer CSV receipt write refused"));
                    }
                },
            }
            // Confirm spend lands only once the pending receipt exists.
            if confirm.is_some() {
                let spent = tx
                    .execute(
                        "UPDATE app_csv_confirms SET state='used',decided=? WHERE context_id=? AND request_id=? AND state='open'",
                        params![now(), context, request_id],
                    )
                    .map_err(|e| Error::internal(e.to_string()))?;
                if spent != 1 {
                    return Err(Error::rejected("customer CSV confirm is already spent"));
                }
            }
            tx.commit().map_err(|e| Error::internal(e.to_string()))?;
        }
        // Per-row transactions: a failure records its row, never the file.
        let refused = |error: &Error| refusal_reason(&error.to_string());
        let mut applied = 0;
        let mut skipped = 0;
        let mut failed = 0;
        let mut outcomes: Vec<Value> = Vec::with_capacity(plan.len());
        for (row, apply) in plan.iter().zip(applies.iter()) {
            let (outcome, reason) = match apply {
                Apply::Skip(why) => {
                    skipped += 1;
                    ("skipped", Some(*why))
                }
                Apply::Create(profile) => {
                    let stored =
                        self.app_record_create_as(context, &row.record_id, profile, None, human);
                    match stored {
                        Ok(_) => {
                            applied += 1;
                            ("created", None)
                        }
                        Err(error) => {
                            failed += 1;
                            ("failed", Some(refused(&error)))
                        }
                    }
                }
                Apply::Update(profile, revision) => {
                    let stored = self.update_record(
                        context,
                        &row.record_id,
                        *revision,
                        profile,
                        None,
                        true,
                        "operator",
                        human,
                    );
                    match stored {
                        Ok(_) => {
                            applied += 1;
                            ("updated", None)
                        }
                        Err(error) => {
                            failed += 1;
                            ("failed", Some(refused(&error)))
                        }
                    }
                }
            };
            outcomes.push(json!({"row": row.number, "record_id": row.record_id, "outcome": outcome, "reason": reason}));
        }
        let result = json!({
            "request_id": request_id,
            "preview_token": token,
            "replayed": false,
            "summary": {"applied": applied, "skipped": skipped, "failed": failed},
            "rows": outcomes,
        });
        // Complete the reserved receipt with the per-row outcome.
        // Rows are committed; only their attribution was pending.
        {
            let conn = self.conn();
            let stored = result.to_string();
            let completed = conn
                .execute(
                    "UPDATE app_record_csv_imports SET result=?, state='complete', at=? WHERE request_id=? AND state='pending'",
                    params![stored, now(), request_id],
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            if completed != 1 {
                // The reservation vanished mid-import: rows stand but
                // unattributable. Fail loudly, never silently.
                return Err(Error::internal("customer CSV receipt write refused"));
            }
        }
        Ok(result)
    }

    /// CAD-1014: mint the host-bound confirm receipt for one previewed
    /// CSV import. OPERATOR PATH ONLY — the daemon RPC gates this to the
    /// operator connection. The mint stamps the byte-binding
    /// `preview_token`, the request id, the exact `decisions` digest, and
    /// now carries the confirmed `csv_text` + normalized `decisions` ON
    /// the row — the durable plan the assistant import resolves by
    /// `request_id`+`confirm_token` instead of the agent re-sending bytes
    /// over a text-only scoped chat (CSV runs to 256KiB, the message is
    /// ≤48KB). The agent can therefore never substitute bytes, a preview
    /// token or a decision set the operator did not confirm — the bytes
    /// are literally not on the wire. A fresh one-use nonce the agent
    /// cannot mint or forge (server uuid) is the redeem key.
    /// An identical re-confirm replays the minted row; a changed plan
    /// under the same request id refuses.
    /// A genuine scoped chat message is NOT the confirmation — this
    /// nonce, minted by the operator's confirm action, is.
    pub fn app_record_csv_confirm(
        &self,
        context: &str,
        request_id: &str,
        preview_token: &str,
        decisions_digest: &str,
        csv_text: &str,
        decisions: &Value,
    ) -> Result<Value> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request_id, "request ID")?;
        if preview_token.len() > 128 || !preview_token.starts_with("sha256:") {
            return Err(Error::rejected(
                "customer CSV preview token is out of bounds",
            ));
        }
        if decisions_digest.len() > 128 || !decisions_digest.starts_with("sha256:") {
            return Err(Error::rejected(
                "customer CSV decisions digest is out of bounds",
            ));
        }
        if csv_text.is_empty() || csv_text.len() > CSV_TEXT_BYTES {
            return Err(Error::rejected("customer CSV text is out of bounds"));
        }
        // The stored decisions are the normalized JSON array the digest
        // binds — re-verify the caller's digest matches these bytes so a
        // mismatched pair can never be minted.
        if !decisions.is_array() || decisions.as_array().is_some_and(|d| d.len() > CSV_ROWS_MAX) {
            return Err(Error::rejected("customer CSV decisions exceed their bound"));
        }
        if csv_decisions_digest(decisions)? != decisions_digest {
            return Err(Error::rejected(
                "customer CSV decisions digest does not match the decisions",
            ));
        }
        // The preview_token must bind THESE bytes — a confirm over bytes
        // that never previewed under this token refuses.
        if material_digest(&json!({
            "domain": "cadence-app-record-csv-preview-v1",
            "install_id": self.install_id,
            "context_id": context,
            "csv": csv_text,
        })) != preview_token
        {
            return Err(Error::rejected(
                "customer CSV preview token does not bind these bytes",
            ));
        }
        let conn = self.conn();
        if let Some((stored_nonce, stored_state)) = conn
            .query_row(
                "SELECT nonce,state FROM app_csv_confirms WHERE context_id=? AND request_id=?",
                params![context, request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?
        {
            // Idempotent re-confirm of the SAME bound plan returns the
            // same nonce; a different plan under this request id refuses.
            let bound: (String, String, String, String) = conn
                .query_row(
                    "SELECT preview_token,decisions_digest,csv_text,decisions FROM app_csv_confirms WHERE context_id=? AND request_id=?",
                    params![context, request_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(|e| Error::internal(e.to_string()))?;
            let decisions_stored =
                serde_json::to_string(decisions).map_err(|e| Error::internal(e.to_string()))?;
            if bound.0 == preview_token
                && bound.1 == decisions_digest
                && bound.2 == csv_text
                && bound.3 == decisions_stored
            {
                return Ok(
                    json!({"confirm_token": stored_nonce, "state": stored_state, "request_id": request_id}),
                );
            }
            return Err(Error::rejected(
                "customer CSV confirm request id is bound to a different plan",
            ));
        }
        let nonce = format!("confirm-{}", Uuid::new_v4().simple());
        let decisions_stored =
            serde_json::to_string(decisions).map_err(|e| Error::internal(e.to_string()))?;
        conn.execute(
            "INSERT INTO app_csv_confirms(context_id,request_id,preview_token,decisions_digest,csv_text,decisions,nonce,state,created) VALUES(?,?,?,?,?,?,?,'open',?)",
            params![context, request_id, preview_token, decisions_digest, csv_text, decisions_stored, nonce, now()],
        )
        .map_err(|e| {
            if record_claim_conflict(&e) {
                Error::rejected("customer CSV confirm request id is already used")
            } else {
                Error::internal(e.to_string())
            }
        })?;
        Ok(json!({"confirm_token": nonce, "state": "open", "request_id": request_id}))
    }

    /// CAD-1014: resolve the confirmed plan bytes + decisions for the
    /// assistant import. The agent supplies only `request_id` and its
    /// `confirm_token` nonce; the host returns the stored `csv_text`,
    /// the normalized `decisions` and the `decisions_digest`/`preview_token`
    /// they bind. A nonce that does not match the open/used row for this
    /// request refuses — the agent can never pull bytes it was not handed
    /// the nonce to. The row is the durable intent: immutable, server-held,
    /// and the single source of the bytes the import applies.
    pub fn app_record_csv_confirm_plan(
        &self,
        context: &str,
        request_id: &str,
        confirm_token: &str,
    ) -> Result<(String, Value, String, String)> {
        crate::proto::identifier(context, "context ID")?;
        crate::proto::identifier(request_id, "request ID")?;
        if confirm_token.is_empty() || confirm_token.len() > 128 {
            return Err(Error::rejected("customer CSV confirm token is malformed"));
        }
        let conn = self.conn();
        let row: Option<(String, String, String, String)> = conn
            .query_row(
                "SELECT csv_text,decisions,decisions_digest,preview_token FROM app_csv_confirms WHERE context_id=? AND request_id=? AND nonce=?",
                params![context, request_id, confirm_token],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| Error::internal(e.to_string()))?;
        let Some((csv_text, decisions_stored, digest, preview_token)) = row else {
            return Err(Error::rejected(
                "customer CSV import needs the operator's confirm of this exact previewed plan",
            ));
        };
        let decisions: Value = serde_json::from_str(&decisions_stored)
            .map_err(|_| Error::internal("customer CSV confirm plan is corrupt"))?;
        Ok((csv_text, decisions, digest, preview_token))
    }
}
