use super::*;
use crate::secret::{Allowlist, Severity};
use rusqlite::types::ValueRef;

/// Write a portable bundle (`cadence.sqlite3` + `manifest.json`) into the
/// new directory `out`. Fails closed: a blocking secret-scan finding, or
/// any other error, removes `out` again.
pub fn export(state_dir: &Path, out: &Path) -> Result<Value> {
    let _custody_paths = refuse_custody_output(state_dir, out)?;
    let live = db_file(state_dir);
    if !live.is_file() {
        return Err(Error::rejected(format!(
            "no cadence database at {}",
            live.display()
        )));
    }
    // A malformed allowlist refuses before any namespace allocation.
    let allow = Allowlist::load(state_dir)?;
    let mut output = ArtifactDir::open(out, true)?;
    export_into(&live, &mut output, &allow)
}

pub(super) fn export_into(
    live: &Path,
    output: &mut ArtifactDir,
    allow: &Allowlist,
) -> Result<Value> {
    let out = output.view()?;
    let temp_name = format!(".{BUNDLE_DB}.partial");
    let partial = output.file_path(temp_name.as_ref())?;
    artifact_snapshot(live, output, temp_name.as_ref())?;
    output.sqlite_sidecars(temp_name.as_ref())?;
    let scrub = scrub(&partial, false)?;
    let scrubbed = scrub.columns.clone();
    let scan = scan_db(&partial, allow)?;
    let (integrity, schema) = inspect(&partial)?;
    require_ok(&partial, &integrity)?;
    let repos = discover_repos(&partial)?;
    let db = out.join(BUNDLE_DB);
    output.clean_sidecars(temp_name.as_ref())?;
    output.publish(temp_name.as_ref(), BUNDLE_DB.as_ref())?;
    let (sha256, bytes) = hash_file(&db)?;
    let now = epoch_now();
    let manifest = Manifest {
        format: FORMAT.into(),
        kind: Kind::Export,
        reason: "export".into(),
        created_at: crate::issue::time::iso(now as i64),
        created_epoch: now,
        db_file: BUNDLE_DB.into(),
        sha256,
        bytes,
        schema_version: schema,
        integrity_check: integrity,
        versions: versions(),
        repos,
        export: Some(ExportInfo {
            contains: EXPORT_CONTAINS.iter().map(|s| s.to_string()).collect(),
            excludes: EXPORT_EXCLUDES.iter().map(|s| s.to_string()).collect(),
            scrubbed: scrubbed.clone(),
            redacted_tokens: scrub.redacted_values,
            redacted_cells: scrub.redacted_cells,
            scanned_cells: scan.cells,
            scan_warnings: scan.warnings.len(),
        }),
        app_records: Vec::new(),
        app_installations: Vec::new(),
    };
    let text = serde_json::to_string_pretty(&manifest)?;
    secret::guard_with("export manifest", &text, allow)?;
    let manifest_path = out.join(BUNDLE_MANIFEST);
    artifact_write(output, BUNDLE_MANIFEST.as_ref(), text.as_bytes())?;
    verify(&manifest_path)?;
    output.commit()?;
    Ok(json!({
        "export": true,
        "bundle": output.public_path(std::ffi::OsStr::new("")),
        "manifest": output.public_path(BUNDLE_MANIFEST.as_ref()),
        "sha256": manifest.sha256,
        "bytes": manifest.bytes,
        "schema_version": manifest.schema_version,
        "repos": manifest.repos,
        "scrubbed": scrubbed,
        "redacted": {"tokens": scrub.redacted_values, "cells": scrub.redacted_cells},
        "scan": {
            "cells": scan.cells,
            "warnings": scan.warnings.len(),
            "warning_locations": scan.warnings.iter().take(LIST_CAP).collect::<Vec<_>>(),
            "rules": format!("gitleaks {} + cadence", secret::GITLEAKS_VERSION),
        },
    }))
}

/// Null the token-bearing columns, then rebuild the file so freed pages
/// (deleted rows, old values) are not carried along.
pub(super) fn scrub(db: &Path, redact_history_secrets: bool) -> Result<Scrub> {
    // CAD-1011: a durable-sealed or latch-carrying source must not be
    // copy-transformed into a production-usable db — refuse at the source.
    crate::store::preflight_writer_guard(db)?;
    let conn = Connection::open(db)?;
    // Turn tokens live on in event payloads and prose long after the
    // messages row, and a token spells out its generation. Redact every
    // token-shaped value everywhere before the columns are nulled.
    let shape = token_shape();
    let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
    crate::store::require_legacy_writer_tx(&tx)?;
    let redaction = redact_turn_tokens(&tx, &shape)?;
    let redacted_message_bodies = if redact_history_secrets {
        Some(redact_message_bodies(&tx)?)
    } else {
        None
    };
    let mut scrubbed = Vec::new();
    for (table, column) in SCRUB_COLUMNS {
        if has_column(&tx, table, column)? {
            tx.execute(&format!("UPDATE {table} SET {column}=NULL"), [])?;
            scrubbed.push(format!("{table}.{column}"));
        }
    }
    tx.commit()?;
    // The only caller supplies its own private export-partial copy, never
    // the live store. VACUUM cannot run inside the write transaction.
    conn.execute_batch("VACUUM")?;
    conn.close().map_err(|(_, e)| e)?;
    refuse_remaining_tokens(db, &shape, redaction.matcher.as_ref())?;
    Ok(Scrub {
        columns: scrubbed,
        redacted_values: redaction.values,
        redacted_cells: redaction.cells,
        redacted_message_bodies,
    })
}

pub(super) struct Scrub {
    pub(super) columns: Vec<String>,
    pub(super) redacted_values: usize,
    pub(super) redacted_cells: u64,
    pub(super) redacted_message_bodies: Option<u64>,
}

/// Sanitize free-form history only on the caller's private export copy.
/// Other cells still face the final scan. The enclosing scrub VACUUM removes
/// freed pages after these updates, so old credential bytes cannot survive.
pub(super) fn redact_message_bodies(tx: &rusqlite::Transaction<'_>) -> Result<u64> {
    let mut updates = Vec::new();
    {
        let mut stmt = tx.prepare("SELECT rowid, body FROM messages WHERE typeof(body)='text'")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let value = row.get_ref(1)?;
            let Ok(body) = value.as_str() else {
                continue;
            };
            let redacted = secret::redact_text(body)?;
            if redacted != body {
                updates.push((row.get::<_, i64>(0)?, redacted));
            }
        }
    }
    let mut changed = 0;
    let mut update = tx.prepare("UPDATE messages SET body=?1 WHERE rowid=?2")?;
    for (rowid, body) in updates {
        changed += update.execute(rusqlite::params![body, rowid])? as u64;
    }
    Ok(changed)
}

pub(super) struct Redaction {
    pub(super) values: usize,
    pub(super) cells: u64,
    pub(super) matcher: Option<aho_corasick::AhoCorasick>,
}

/// What a redacted turn token or generation reads as in an export.
pub const REDACTED: &str = "[redacted]";

pub(super) fn user_tables(conn: &Connection) -> Result<Vec<String>> {
    Ok(conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Visit every TEXT cell: `(table, column, rowid, text)`.
pub(super) fn each_text_cell(
    conn: &Connection,
    mut f: impl FnMut(&str, &str, i64, &str) -> Result<()>,
) -> Result<()> {
    for table in user_tables(conn)? {
        let mut stmt = conn.prepare(&format!("SELECT rowid, * FROM {}", quote_ident(&table)))?;
        let columns: Vec<String> = stmt
            .column_names()
            .iter()
            .skip(1)
            .map(|s| s.to_string())
            .collect();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let rowid: i64 = row.get(0)?;
            for (i, column) in columns.iter().enumerate() {
                let text = match row.get_ref(i + 1)? {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes),
                    _ => continue,
                };
                f(&table, column, rowid, &text)?;
            }
        }
    }
    Ok(())
}

/// The registry's turn-token shape (CAD-407); group 1 is the generation.
pub(super) fn token_shape() -> regex::Regex {
    regex::Regex::new(&crate::adapter::registry::turn_token_pattern())
        .expect("the registry's turn-token pattern compiles")
}

/// An endpoint generation logged on its own under a JSON `"generation"`
/// key — the `ready` and `pane_root` event payloads — at any JSON escape
/// depth (CAD-424). Group 1 is the generation. `owner_generation` and
/// other keys that merely end in `generation` do not match.
pub(super) fn logged_generation_shape() -> regex::Regex {
    regex::Regex::new(&format!(
        r#"\\*"generation\\*"\s*:\s*\\*"({})\\*""#,
        crate::adapter::registry::TURN_TOKEN_GENERATION
    ))
    .expect("the logged-generation pattern compiles")
}

/// Every turn token in the snapshot and the generation each is bound to.
/// A value counts only when it has the registry's token shape
/// (`<prefix>-<hex12|hex32>-<hex32>`), and then wherever it stands: any
/// table or column, under any JSON key or none, inside escaped JSON
/// (CAD-407). Prose under a `"turn_id"` key is not a token. Generations
/// — spelled inside each token, a generation-shaped `agents.generation`,
/// or a generation-shaped value under a JSON `"generation"` key (CAD-424:
/// an old endpoint's `ready` event outlives every token naming it) — are
/// redacted where they stand alone too. Each occurrence in any text cell
/// is replaced with [`REDACTED`].
pub(super) fn redact_turn_tokens(
    conn: &rusqlite::Transaction<'_>,
    shape: &regex::Regex,
) -> Result<Redaction> {
    let generation_shape = regex::Regex::new(&format!(
        "^(?:{})$",
        crate::adapter::registry::TURN_TOKEN_GENERATION
    ))
    .map_err(|e| Error::internal(format!("generation pattern: {e}")))?;
    let mut values = std::collections::BTreeSet::new();
    if has_column(conn, "agents", "generation")? {
        let mut stmt =
            conn.prepare("SELECT DISTINCT generation FROM agents WHERE generation IS NOT NULL")?;
        for value in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let value = value?;
            if generation_shape.is_match(&value) {
                values.insert(value);
            }
        }
    }
    // messages.turn_id is a text cell like any other.
    let logged_generation = logged_generation_shape();
    each_text_cell(conn, |_, _, _, text| {
        for caps in shape.captures_iter(text) {
            values.insert(caps[0].to_string());
            values.insert(caps[1].to_string());
        }
        for caps in logged_generation.captures_iter(text) {
            values.insert(caps[1].to_string());
        }
        Ok(())
    })?;
    if values.is_empty() {
        return Ok(Redaction {
            values: 0,
            cells: 0,
            matcher: None,
        });
    }
    let matcher = aho_corasick::AhoCorasick::builder()
        .match_kind(aho_corasick::MatchKind::LeftmostLongest)
        .build(&values)
        .map_err(|e| Error::internal(format!("token matcher: {e}")))?;
    let mut updates: Vec<(String, String, i64, String)> = Vec::new();
    each_text_cell(conn, |table, column, rowid, text| {
        if matcher.is_match(text) {
            let replaced = matcher.replace_all(text, &vec![REDACTED; values.len()]);
            updates.push((table.into(), column.into(), rowid, replaced));
        }
        Ok(())
    })?;
    for (table, column, rowid, text) in &updates {
        conn.execute(
            &format!(
                "UPDATE {} SET {}=?1 WHERE rowid=?2",
                quote_ident(table),
                quote_ident(column)
            ),
            params![text, rowid],
        )?;
    }
    Ok(Redaction {
        values: values.len(),
        cells: updates.len() as u64,
        matcher: Some(matcher),
    })
}

/// Fail closed: after redaction, no token-shaped value, no redacted
/// generation and no generation under a `"generation"` key may be left
/// anywhere in the file. Each cell is read through JSON `\uXXXX` escapes,
/// so a token or generation spelled with them — which cannot be redacted
/// in place — refuses the export.
pub(super) fn refuse_remaining_tokens(
    db: &Path,
    shape: &regex::Regex,
    matcher: Option<&aho_corasick::AhoCorasick>,
) -> Result<()> {
    let escape = regex::Regex::new(r"\\u([0-9a-fA-F]{4})")
        .map_err(|e| Error::internal(format!("escape pattern: {e}")))?;
    let logged_generation = logged_generation_shape();
    let conn = crate::store::open_read_only(db)?;
    let mut left: Vec<String> = Vec::new();
    each_text_cell(&conn, |table, column, rowid, text| {
        let text = escape.replace_all(text, |caps: &regex::Captures| {
            u32::from_str_radix(&caps[1], 16)
                .ok()
                .and_then(char::from_u32)
                .map_or_else(|| caps[0].to_string(), String::from)
        });
        let found = shape.is_match(&text)
            || logged_generation.is_match(&text)
            || matcher.is_some_and(|m| m.is_match(text.as_ref()));
        if found && left.len() < LIST_CAP {
            left.push(format!("{table}.{column} rowid {rowid}"));
        }
        Ok(())
    })?;
    if !left.is_empty() {
        return Err(Error::rejected(format!(
            "export refused: turn tokens are still present after redaction ({}); \
             nothing was written",
            left.join("; ")
        )));
    }
    Ok(())
}

pub(super) struct DbScan {
    pub(super) cells: u64,
    pub(super) warnings: Vec<Value>,
}

/// Scan every text cell of every table. Any blocking finding refuses.
pub(super) fn scan_db(db: &Path, allow: &Allowlist) -> Result<DbScan> {
    let conn = crate::store::open_read_only(db)?;
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type='table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut cells = 0u64;
    let mut block: Vec<Value> = Vec::new();
    let mut warnings: Vec<Value> = Vec::new();
    for table in &tables {
        let mut stmt = conn.prepare(&format!("SELECT rowid, * FROM {}", quote_ident(table)))?;
        let columns: Vec<String> = stmt
            .column_names()
            .iter()
            .skip(1)
            .map(|s| s.to_string())
            .collect();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let rowid: i64 = row.get(0)?;
            for (i, column) in columns.iter().enumerate() {
                let text = match row.get_ref(i + 1)? {
                    ValueRef::Text(bytes) | ValueRef::Blob(bytes) => String::from_utf8_lossy(bytes),
                    _ => continue,
                };
                cells += 1;
                for finding in secret::scan(&text, None)? {
                    if allow.permits(&finding) {
                        continue;
                    }
                    let at = json!({
                        "at": format!("{table}.{column}"),
                        "rowid": rowid,
                        "rule": finding.rule,
                        "redacted": finding.redacted,
                        "fingerprint": finding.fingerprint,
                    });
                    match finding.severity {
                        Severity::Block => block.push(at),
                        Severity::Warn => warnings.push(at),
                    }
                }
            }
        }
    }
    if !block.is_empty() {
        let list = block
            .iter()
            .take(LIST_CAP)
            .map(|f| {
                format!(
                    "{} rowid {}: rule {} ({}) fingerprint {}",
                    f["at"].as_str().unwrap_or_default(),
                    f["rowid"],
                    f["rule"].as_str().unwrap_or_default(),
                    f["redacted"].as_str().unwrap_or_default(),
                    f["fingerprint"].as_str().unwrap_or_default(),
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        let more = block.len().saturating_sub(LIST_CAP);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        return Err(Error::invalid(
            "secret_detected",
            format!(
                "export refused: {} credential-shaped value(s) in the store ({list}{more}). \
                 Nothing was written. Redact those rows, or have the operator allowlist a \
                 false positive by rule and fingerprint in <state dir>/{}.",
                block.len(),
                secret::ALLOWLIST_FILE
            ),
        ));
    }
    Ok(DbScan { cells, warnings })
}

// ---------- restore ----------
