//! CAD-2944 / CAD-2943: Project Financials bridge (budgets, variations,
//! client/vendor quotations, milestone invoices, 3-way matched vendor bills,
//! vendor roster) and scoped external share links stored in SQLite (v72).
//!
//! Accounting remains the single source of truth for GL/AP/AR/Contacts;
//! Business Templates remains the renderer for approved quotations/invoices.
//! These tables hold project-level commercial commitments, rollups, and typed
//! refs behind the daemon's operator/owner authorization gates.

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{now, Store};
use crate::error::{Error, Result};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS project_budget_lines(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    code TEXT NOT NULL,
    category TEXT NOT NULL,
    budget_minor INTEGER NOT NULL DEFAULT 0,
    committed_minor INTEGER NOT NULL DEFAULT 0,
    actual_minor INTEGER NOT NULL DEFAULT 0,
    vendor_name TEXT NOT NULL DEFAULT '',
    currency TEXT NOT NULL DEFAULT 'HK$',
    updated_at REAL NOT NULL,
    UNIQUE(project_key, code));
CREATE INDEX IF NOT EXISTS project_budget_lines_proj ON project_budget_lines(project_key);

CREATE TABLE IF NOT EXISTS project_variations(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    title TEXT NOT NULL,
    task_id TEXT,
    cost_code TEXT NOT NULL,
    revenue_delta_minor INTEGER NOT NULL DEFAULT 0,
    cost_delta_minor INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN ('pending','approved','rejected')),
    approved_by TEXT,
    approved_at REAL,
    approved_source TEXT,
    created_at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS project_variations_proj ON project_variations(project_key);

CREATE TABLE IF NOT EXISTS project_quotations(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    direction TEXT NOT NULL CHECK(direction IN ('client_quote','vendor_quote')),
    title TEXT NOT NULL,
    vendor_name TEXT NOT NULL DEFAULT '',
    trade TEXT NOT NULL DEFAULT '',
    cost_code TEXT NOT NULL DEFAULT '',
    template_name TEXT NOT NULL DEFAULT '',
    version TEXT NOT NULL DEFAULT 'v1',
    amount_minor INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN ('draft','approved','sent','accepted','comparing','awarded','declined')),
    note TEXT NOT NULL DEFAULT '',
    task_id TEXT,
    business_doc_id TEXT,
    decided_by TEXT,
    decided_at REAL,
    created_at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS project_quotations_proj ON project_quotations(project_key);

CREATE TABLE IF NOT EXISTS project_invoices_bills(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    direction TEXT NOT NULL CHECK(direction IN ('client_invoice','vendor_bill')),
    title TEXT NOT NULL,
    vendor_name TEXT NOT NULL DEFAULT '',
    cost_code TEXT NOT NULL DEFAULT '',
    milestone_id TEXT,
    amount_minor INTEGER NOT NULL DEFAULT 0,
    due_date TEXT NOT NULL DEFAULT '',
    po_match INTEGER NOT NULL DEFAULT 0,
    verified_match INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN ('scheduled','ready_to_draft','draft_in_accounting','issued','paid','needs_approval','flagged','approved_posted')),
    accounting_ref TEXT,
    flag_note TEXT NOT NULL DEFAULT '',
    task_id TEXT,
    decided_by TEXT,
    decided_at REAL,
    created_at REAL NOT NULL);
CREATE INDEX IF NOT EXISTS project_invoices_bills_proj ON project_invoices_bills(project_key);

CREATE TABLE IF NOT EXISTS project_vendors(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    name TEXT NOT NULL,
    trade TEXT NOT NULL DEFAULT '',
    contact_name TEXT NOT NULL DEFAULT '',
    payment_terms TEXT NOT NULL DEFAULT 'Net 30',
    committed_minor INTEGER NOT NULL DEFAULT 0,
    billed_minor INTEGER NOT NULL DEFAULT 0,
    accounting_contact_ref TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'active',
    created_at REAL NOT NULL,
    UNIQUE(project_key, name));
CREATE INDEX IF NOT EXISTS project_vendors_proj ON project_vendors(project_key);

CREATE TABLE IF NOT EXISTS project_share_links(
    id TEXT PRIMARY KEY,
    project_key TEXT NOT NULL,
    task_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('client_signoff','vendor_upload')),
    version INTEGER NOT NULL DEFAULT 1,
    token_sha256 TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL CHECK(status IN ('active','revoked')),
    created_by TEXT NOT NULL,
    created_at REAL NOT NULL,
    revoked_at REAL);
CREATE INDEX IF NOT EXISTS project_share_links_proj ON project_share_links(project_key, task_id);
";

fn new_row_id(prefix: &str) -> String {
    let raw = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{}", &raw[..12])
}

fn token_digest(raw_token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw_token.as_bytes());
    format!("{:x}", hasher.finalize())
}

impl Store {
    /// Full Financials rollup + child lists for one project.
    pub fn project_financials_summary(&self, project_key: &str) -> Result<Value> {
        self.read_tx(|tx| {
            let mut budget_lines = Vec::new();
            let mut currency = "HK$".to_string();
            let mut revised_budget_minor: i64 = 0;
            let mut committed_minor: i64 = 0;
            let mut actual_minor: i64 = 0;
            let mut forecast_cost_minor: i64 = 0;
            let b_rows = tx.query_map(
                "SELECT id, code, category, budget_minor, committed_minor, actual_minor, vendor_name, currency
                 FROM project_budget_lines WHERE project_key=?1 ORDER BY code ASC",
                params![project_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                    ))
                },
            )?;
            for (id, code, category, budget, committed, actual, vendor, cur) in b_rows {
                currency = cur.clone();
                revised_budget_minor += budget;
                committed_minor += committed;
                actual_minor += actual;
                forecast_cost_minor += budget.max(committed).max(actual);
                budget_lines.push(json!({
                    "id": id,
                    "code": code,
                    "category": category,
                    "budget_minor": budget,
                    "committed_minor": committed,
                    "actual_minor": actual,
                    "vendor_name": vendor,
                    "currency": cur,
                }));
            }

            let mut variations = Vec::new();
            let mut approved_rev_delta: i64 = 0;
            let mut pending_variations: i64 = 0;
            let v_rows = tx.query_map(
                "SELECT id, title, task_id, cost_code, revenue_delta_minor, cost_delta_minor, status, approved_by, approved_source
                 FROM project_variations WHERE project_key=?1 ORDER BY created_at DESC",
                params![project_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, Option<String>>(8)?,
                    ))
                },
            )?;
            for (id, title, task_id, cost_code, rev_d, cost_d, status, by, src) in v_rows {
                if status == "approved" {
                    approved_rev_delta += rev_d;
                } else if status == "pending" {
                    pending_variations += 1;
                }
                variations.push(json!({
                    "id": id,
                    "title": title,
                    "task_id": task_id,
                    "cost_code": cost_code,
                    "revenue_delta_minor": rev_d,
                    "cost_delta_minor": cost_d,
                    "status": status,
                    "approved_by": by,
                    "approved_source": src,
                }));
            }

            let mut client_quotes = Vec::new();
            let mut vendor_quotes = Vec::new();
            let mut quotations = Vec::new();
            let mut accepted_quotes_minor: i64 = 0;
            let q_rows = tx.query_map(
                "SELECT id, direction, title, vendor_name, trade, cost_code, template_name, version, amount_minor, status, note, task_id, business_doc_id
                 FROM project_quotations WHERE project_key=?1 ORDER BY created_at DESC",
                params![project_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, String>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, Option<String>>(12)?,
                    ))
                },
            )?;
            for (id, dir, title, vendor, trade, code, tmpl, ver, amt, st, note, tid, doc_id) in q_rows {
                if (dir == "client" || dir == "client_quote") && st == "accepted" {
                    accepted_quotes_minor += amt;
                }
                let item = json!({
                    "id": id, "direction": dir, "title": title, "vendor_name": vendor,
                    "trade": trade, "cost_code": code, "template_name": tmpl,
                    "version": ver, "amount_minor": amt, "status": st,
                    "note": note, "task_id": tid, "business_doc_id": doc_id,
                });
                quotations.push(item.clone());
                if dir == "client" || dir == "client_quote" {
                    client_quotes.push(item);
                } else {
                    vendor_quotes.push(item);
                }
            }

            let mut client_invoices = Vec::new();
            let mut vendor_bills = Vec::new();
            let mut invoices_bills = Vec::new();
            let mut billed_minor: i64 = 0;
            let mut pending_bills: i64 = 0;
            let i_rows = tx.query_map(
                "SELECT id, direction, title, vendor_name, cost_code, milestone_id, amount_minor, due_date, po_match, verified_match, status, accounting_ref, flag_note, task_id
                 FROM project_invoices_bills WHERE project_key=?1 ORDER BY created_at DESC",
                params![project_key],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)? != 0,
                        r.get::<_, i64>(9)? != 0,
                        r.get::<_, String>(10)?,
                        r.get::<_, Option<String>>(11)?,
                        r.get::<_, String>(12)?,
                        r.get::<_, Option<String>>(13)?,
                    ))
                },
            )?;
            for (id, dir, title, vendor, code, ms, amt, due, po, ver, st, aref, fnote, tid) in i_rows {
                let item = json!({
                    "id": id, "direction": dir, "title": title, "vendor_name": vendor,
                    "cost_code": code, "milestone_id": ms, "amount_minor": amt,
                    "due_date": due, "po_match": po, "verified_match": ver,
                    "status": st, "accounting_ref": aref, "flag_note": fnote, "task_id": tid,
                });
                invoices_bills.push(item.clone());
                if dir == "client_invoice" {
                    if st != "scheduled" {
                        billed_minor += amt;
                    }
                    client_invoices.push(item);
                } else {
                    if st != "approved" && st != "paid" {
                        pending_bills += 1;
                    }
                    vendor_bills.push(item);
                }
            }

            let vendors = tx.query_map(
                "SELECT id, name, trade, contact_name, payment_terms, committed_minor, billed_minor, accounting_contact_ref, status
                 FROM project_vendors WHERE project_key=?1 ORDER BY name ASC",
                params![project_key],
                |r| {
                    let billed = r.get::<_, i64>(6)?;
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "name": r.get::<_, String>(1)?,
                        "trade": r.get::<_, String>(2)?,
                        "contact_name": r.get::<_, String>(3)?,
                        "payment_terms": r.get::<_, String>(4)?,
                        "committed_minor": r.get::<_, i64>(5)?,
                        "billed_minor": billed,
                        "paid_minor": billed,
                        "accounting_contact_ref": r.get::<_, String>(7)?,
                        "status": r.get::<_, String>(8)?,
                    }))
                },
            )?;

            let share_links = tx.query_map(
                "SELECT id, task_id, kind, version, status, created_by, created_at, revoked_at
                 FROM project_share_links WHERE project_key=?1 ORDER BY created_at DESC",
                params![project_key],
                |r| {
                    Ok(json!({
                        "id": r.get::<_, String>(0)?,
                        "task_id": r.get::<_, String>(1)?,
                        "kind": r.get::<_, String>(2)?,
                        "version": r.get::<_, i64>(3)?,
                        "status": r.get::<_, String>(4)?,
                        "created_by": r.get::<_, String>(5)?,
                        "created_at": r.get::<_, f64>(6)?,
                        "revoked_at": r.get::<_, Option<f64>>(7)?,
                    }))
                },
            )?;

            let contract_value_minor = accepted_quotes_minor + approved_rev_delta;
            let forecast_margin_minor = contract_value_minor - forecast_cost_minor;
            let forecast_margin_pct = if contract_value_minor > 0 {
                (forecast_margin_minor as f64 / contract_value_minor as f64) * 100.0
            } else {
                0.0
            };
            Ok(json!({
                "project": project_key,
                "currency": currency,
                "kpis": {
                    "contract_value_minor": contract_value_minor,
                    "contract_minor": contract_value_minor,
                    "revised_budget_minor": revised_budget_minor,
                    "budget_minor": revised_budget_minor,
                    "committed_minor": committed_minor,
                    "actual_minor": actual_minor,
                    "billed_minor": billed_minor,
                    "forecast_margin_minor": forecast_margin_minor,
                    "forecast_margin_pct": forecast_margin_pct,
                    "pending_variations": pending_variations,
                    "pending_bills": pending_bills,
                },
                "budget_lines": budget_lines,
                "variations": variations,
                "quotations": quotations,
                "client_quotes": client_quotes,
                "vendor_quotes": vendor_quotes,
                "invoices_bills": invoices_bills,
                "client_invoices": client_invoices,
                "vendor_bills": vendor_bills,
                "vendors": vendors,
                "share_links": share_links,
            }))
        })
    }

    pub fn upsert_budget_line(
        &self,
        project_key: &str,
        code: &str,
        category: &str,
        budget_minor: i64,
        vendor_name: &str,
        currency: &str,
    ) -> Result<Value> {
        let code = code.trim();
        let category = category.trim();
        if code.is_empty() || category.is_empty() {
            return Err(Error::rejected(
                "budget line requires non-empty code and category",
            ));
        }
        if budget_minor < 0 {
            return Err(Error::rejected("budget_minor must be non-negative"));
        }
        let id = new_row_id("bgt");
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_budget_lines(id,project_key,code,category,budget_minor,vendor_name,currency,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(project_key,code) DO UPDATE SET
                   category=excluded.category,
                   budget_minor=excluded.budget_minor,
                   vendor_name=excluded.vendor_name,
                   currency=excluded.currency,
                   updated_at=excluded.updated_at",
                params![id, project_key, code, category, budget_minor, vendor_name.trim(), currency.trim(), ts],
            )?;
            Ok(())
        })?;
        Ok(json!({ "project": project_key, "code": code, "budget_minor": budget_minor }))
    }

    pub fn propose_variation(
        &self,
        project_key: &str,
        title: &str,
        cost_code: &str,
        revenue_delta_minor: i64,
        cost_delta_minor: i64,
        task_id: Option<&str>,
    ) -> Result<Value> {
        let title = title.trim();
        if title.is_empty() {
            return Err(Error::rejected("variation title cannot be empty"));
        }
        let id = new_row_id("var");
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_variations(id,project_key,title,task_id,cost_code,revenue_delta_minor,cost_delta_minor,status,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'pending',?8)",
                params![id, project_key, title, task_id, cost_code.trim(), revenue_delta_minor, cost_delta_minor, ts],
            )?;
            Ok(())
        })?;
        Ok(json!({ "id": id, "status": "pending" }))
    }

    pub fn approve_variation(
        &self,
        project_key: &str,
        var_id: &str,
        actor: &str,
        source: &str,
    ) -> Result<Value> {
        let ts = now();
        let (cost_code, cost_delta): (String, i64) = self.write_tx(|tx| {
            let row: Option<(String, i64, String)> = tx
                .query_row_raw(
                    "SELECT cost_code, cost_delta_minor, status FROM project_variations WHERE project_key=?1 AND id=?2",
                    params![project_key, var_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((code, cost_d, status)) = row else {
                return Err(Error::rejected(format!("unknown variation '{var_id}'")));
            };
            if status != "pending" {
                return Err(Error::rejected(format!(
                    "variation '{var_id}' is already '{status}'"
                )));
            }
            tx.execute(
                "UPDATE project_variations SET status='approved', approved_by=?1, approved_at=?2, approved_source=?3 WHERE project_key=?4 AND id=?5",
                params![actor, ts, source.trim(), project_key, var_id],
            )?;
            tx.execute(
                "UPDATE project_budget_lines SET budget_minor=budget_minor+?1, committed_minor=committed_minor+?1, updated_at=?2 WHERE project_key=?3 AND code=?4",
                params![cost_d, ts, project_key, code],
            )?;
            tx.execute(
                "UPDATE project_invoices_bills SET po_match=1, status='needs_approval', flag_note='Variation approved — PO now matches bill' WHERE project_key=?1 AND cost_code=?2 AND status='flagged'",
                params![project_key, code],
            )?;
            Ok((code, cost_d))
        })?;
        Ok(
            json!({ "id": var_id, "status": "approved", "cost_code": cost_code, "cost_delta_minor": cost_delta }),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_quotation(
        &self,
        project_key: &str,
        direction: &str,
        title: &str,
        vendor_name: &str,
        trade: &str,
        cost_code: &str,
        template_name: &str,
        amount_minor: i64,
        note: &str,
        task_id: Option<&str>,
    ) -> Result<Value> {
        let direction = match direction {
            "client" | "client_quote" => "client_quote",
            "vendor" | "vendor_quote" => "vendor_quote",
            _ => {
                return Err(Error::rejected(
                    "direction must be 'client_quote' or 'vendor_quote'",
                ))
            }
        };
        if title.trim().is_empty() || amount_minor <= 0 {
            return Err(Error::rejected(
                "quotation requires title and positive amount_minor",
            ));
        }
        let id = new_row_id("qt");
        let status = if direction == "client_quote" {
            "draft"
        } else {
            "comparing"
        };
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_quotations(id,project_key,direction,title,vendor_name,trade,cost_code,template_name,version,amount_minor,status,note,task_id,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'v1',?9,?10,?11,?12,?13)",
                params![id, project_key, direction, title.trim(), vendor_name.trim(), trade.trim(), cost_code.trim(), template_name.trim(), amount_minor, status, note.trim(), task_id, ts],
            )?;
            Ok(())
        })?;
        Ok(
            json!({ "id": id, "direction": direction, "status": status, "amount_minor": amount_minor }),
        )
    }

    pub fn award_vendor_quote(
        &self,
        project_key: &str,
        quote_id: &str,
        actor: &str,
    ) -> Result<Value> {
        let ts = now();
        let (vendor, cost_code, amount): (String, String, i64) = self.write_tx(|tx| {
            let row: Option<(String, String, String, String, i64, String)> = tx
                .query_row_raw(
                    "SELECT direction, vendor_name, trade, cost_code, amount_minor, status FROM project_quotations WHERE project_key=?1 AND id=?2",
                    params![project_key, quote_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )
                .optional()?;
            let Some((dir, vendor, trade, code, amt, st)) = row else {
                return Err(Error::rejected(format!("unknown quotation '{quote_id}'")));
            };
            if dir != "vendor_quote" || st != "comparing" {
                return Err(Error::rejected(format!(
                    "quotation '{quote_id}' cannot be awarded (direction={dir}, status={st})"
                )));
            }
            tx.execute(
                "UPDATE project_quotations SET status='awarded', decided_by=?1, decided_at=?2 WHERE project_key=?3 AND id=?4",
                params![actor, ts, project_key, quote_id],
            )?;
            if !code.is_empty() {
                tx.execute(
                    "UPDATE project_quotations SET status='declined', decided_by=?1, decided_at=?2 WHERE project_key=?3 AND direction='vendor_quote' AND cost_code=?4 AND id<>?5 AND status='comparing'",
                    params![actor, ts, project_key, code, quote_id],
                )?;
                tx.execute(
                    "UPDATE project_budget_lines SET committed_minor=committed_minor+?1, updated_at=?2 WHERE project_key=?3 AND code=?4",
                    params![amt, ts, project_key, code],
                )?;
            }
            if !vendor.is_empty() {
                let vid = new_row_id("vnd");
                tx.execute(
                    "INSERT INTO project_vendors(id,project_key,name,trade,committed_minor,created_at)
                     VALUES(?1,?2,?3,?4,?5,?6)
                     ON CONFLICT(project_key,name) DO UPDATE SET committed_minor=committed_minor+?5",
                    params![vid, project_key, vendor, trade, amt, ts],
                )?;
            }
            Ok((vendor, code, amt))
        })?;
        Ok(
            json!({ "id": quote_id, "status": "awarded", "vendor_name": vendor, "cost_code": cost_code, "amount_minor": amount }),
        )
    }

    pub fn advance_client_quote(
        &self,
        project_key: &str,
        quote_id: &str,
        actor: &str,
    ) -> Result<Value> {
        let ts = now();
        let next = self.write_tx(|tx| {
            let row: Option<(String, String)> = tx
                .query_row_raw(
                    "SELECT direction, status FROM project_quotations WHERE project_key=?1 AND id=?2",
                    params![project_key, quote_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((dir, st)) = row else {
                return Err(Error::rejected(format!("unknown quotation '{quote_id}'")));
            };
            if dir != "client_quote" {
                return Err(Error::rejected("only client quotations can advance"));
            }
            let next = match st.as_str() {
                "draft" => "sent",
                "approved" | "sent" => "accepted",
                _ => return Err(Error::rejected(format!("quotation '{quote_id}' is already '{st}'"))),
            };
            tx.execute(
                "UPDATE project_quotations SET status=?1, decided_by=?2, decided_at=?3 WHERE project_key=?4 AND id=?5",
                params![next, actor, ts, project_key, quote_id],
            )?;
            Ok(next.to_string())
        })?;
        Ok(json!({ "id": quote_id, "status": next }))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_invoice_or_bill(
        &self,
        project_key: &str,
        direction: &str,
        title: &str,
        vendor_name: &str,
        cost_code: &str,
        milestone_id: Option<&str>,
        amount_minor: i64,
        due_date: &str,
        po_match: bool,
        verified_match: bool,
        flag_note: &str,
        task_id: Option<&str>,
    ) -> Result<Value> {
        if direction != "client_invoice" && direction != "vendor_bill" {
            return Err(Error::rejected(
                "direction must be 'client_invoice' or 'vendor_bill'",
            ));
        }
        if title.trim().is_empty() || amount_minor <= 0 {
            return Err(Error::rejected(
                "invoice/bill requires title and positive amount_minor",
            ));
        }
        let id = new_row_id(if direction == "client_invoice" {
            "ci"
        } else {
            "vb"
        });
        let status = if direction == "client_invoice" {
            "ready_to_draft"
        } else if po_match {
            "needs_approval"
        } else {
            "flagged"
        };
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_invoices_bills(id,project_key,direction,title,vendor_name,cost_code,milestone_id,amount_minor,due_date,po_match,verified_match,status,flag_note,task_id,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
                params![id, project_key, direction, title.trim(), vendor_name.trim(), cost_code.trim(), milestone_id, amount_minor, due_date.trim(), i64::from(po_match), i64::from(verified_match), status, flag_note.trim(), task_id, ts],
            )?;
            Ok(())
        })?;
        Ok(
            json!({ "id": id, "direction": direction, "status": status, "amount_minor": amount_minor }),
        )
    }

    pub fn draft_client_invoice(
        &self,
        project_key: &str,
        inv_id: &str,
        actor: &str,
    ) -> Result<Value> {
        let ts = now();
        let accounting_ref = format!(
            "INV-{}",
            inv_id[inv_id.len().saturating_sub(6)..].to_ascii_uppercase()
        );
        self.write_tx(|tx| {
            let st: Option<String> = tx
                .query_row_raw(
                    "SELECT status FROM project_invoices_bills WHERE project_key=?1 AND id=?2 AND direction='client_invoice'",
                    params![project_key, inv_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(st) = st else {
                return Err(Error::rejected(format!("unknown client invoice '{inv_id}'")));
            };
            if st != "ready_to_draft" && st != "scheduled" {
                return Err(Error::rejected(format!("client invoice '{inv_id}' is already '{st}'")));
            }
            tx.execute(
                "UPDATE project_invoices_bills SET status='draft_in_accounting', accounting_ref=?1, decided_by=?2, decided_at=?3 WHERE project_key=?4 AND id=?5",
                params![accounting_ref, actor, ts, project_key, inv_id],
            )?;
            Ok(())
        })?;
        Ok(
            json!({ "id": inv_id, "status": "draft_in_accounting", "accounting_ref": accounting_ref }),
        )
    }

    pub fn approve_vendor_bill(
        &self,
        project_key: &str,
        bill_id: &str,
        actor: &str,
    ) -> Result<Value> {
        let ts = now();
        let (vendor, cost_code, amount): (String, String, i64) = self.write_tx(|tx| {
            let row: Option<(String, String, i64, String)> = tx
                .query_row_raw(
                    "SELECT vendor_name, cost_code, amount_minor, status FROM project_invoices_bills WHERE project_key=?1 AND id=?2 AND direction='vendor_bill'",
                    params![project_key, bill_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((vendor, code, amt, st)) = row else {
                return Err(Error::rejected(format!("unknown vendor bill '{bill_id}'")));
            };
            if st != "needs_approval" {
                return Err(Error::rejected(format!(
                    "vendor bill '{bill_id}' cannot be approved in status '{st}' (resolve PO/variation mismatch first)"
                )));
            }
            let aref = format!("BILL-{}", bill_id[bill_id.len().saturating_sub(6)..].to_ascii_uppercase());
            tx.execute(
                "UPDATE project_invoices_bills SET status='approved_posted', accounting_ref=?1, decided_by=?2, decided_at=?3 WHERE project_key=?4 AND id=?5",
                params![aref, actor, ts, project_key, bill_id],
            )?;
            if !code.is_empty() {
                tx.execute(
                    "UPDATE project_budget_lines SET actual_minor=actual_minor+?1, updated_at=?2 WHERE project_key=?3 AND code=?4",
                    params![amt, ts, project_key, code],
                )?;
            }
            if !vendor.is_empty() {
                tx.execute(
                    "UPDATE project_vendors SET billed_minor=billed_minor+?1 WHERE project_key=?2 AND name=?3",
                    params![amt, project_key, vendor],
                )?;
            }
            Ok((vendor, code, amt))
        })?;
        Ok(
            json!({ "id": bill_id, "status": "approved_posted", "vendor_name": vendor, "cost_code": cost_code, "amount_minor": amount }),
        )
    }

    pub fn assign_vendor(
        &self,
        project_key: &str,
        name: &str,
        trade: &str,
        contact_name: &str,
        payment_terms: &str,
        accounting_contact_ref: &str,
    ) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::rejected("vendor name cannot be empty"));
        }
        let id = new_row_id("vnd");
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_vendors(id,project_key,name,trade,contact_name,payment_terms,accounting_contact_ref,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(project_key,name) DO UPDATE SET
                   trade=excluded.trade,
                   contact_name=excluded.contact_name,
                   payment_terms=excluded.payment_terms,
                   accounting_contact_ref=excluded.accounting_contact_ref",
                params![id, project_key, name, trade.trim(), contact_name.trim(), payment_terms.trim(), accounting_contact_ref.trim(), ts],
            )?;
            Ok(())
        })?;
        Ok(json!({ "id": id, "project": project_key, "name": name }))
    }

    /// Create a scoped external sign-off or vendor upload link; stores only the
    /// SHA-256 digest of the bearer token and returns the raw token once.
    pub fn create_share_link(
        &self,
        project_key: &str,
        task_id: &str,
        kind: &str,
        version: i64,
        actor: &str,
    ) -> Result<Value> {
        let kind = match kind {
            "signoff" | "client_signoff" => "client_signoff",
            "vendor_upload" => "vendor_upload",
            _ => {
                return Err(Error::rejected(
                    "share link kind must be 'client_signoff' or 'vendor_upload'",
                ))
            }
        };
        let id = new_row_id("shl");
        let raw_token = format!(
            "cad_shl_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let digest = token_digest(&raw_token);
        let ts = now();
        self.write_tx(|tx| {
            tx.execute(
                "INSERT INTO project_share_links(id,project_key,task_id,kind,version,token_sha256,status,created_by,created_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'active',?7,?8)",
                params![id, project_key, task_id, kind, version, digest, actor, ts],
            )?;
            Ok(())
        })?;
        let url = format!("/share/{id}?token={raw_token}");
        Ok(json!({
            "id": id,
            "project": project_key,
            "task_id": task_id,
            "kind": kind,
            "version": version,
            "status": "active",
            "token": raw_token,
            "url": url,
        }))
    }

    pub fn revoke_share_link(&self, project_key: &str, link_id: &str) -> Result<Value> {
        let ts = now();
        let changed = self.write_tx(|tx| {
            tx.execute(
                "UPDATE project_share_links SET status='revoked', revoked_at=?1 WHERE project_key=?2 AND id=?3 AND status='active'",
                params![ts, project_key, link_id],
            )
        })?;
        if changed == 0 {
            return Err(Error::rejected(format!(
                "active share link '{link_id}' not found"
            )));
        }
        Ok(json!({ "id": link_id, "status": "revoked" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn financials_lifecycle_recalculates_kpis_and_hashes_share_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("state.db")).unwrap();

        store
            .upsert_budget_line(
                "harbour",
                "01-MEP",
                "MEP Services",
                600_000,
                "Kowloon MEP",
                "HK$",
            )
            .unwrap();
        let cq = store
            .create_quotation(
                "harbour",
                "client",
                "Main Contract",
                "",
                "",
                "",
                "SOW",
                1_000_000,
                "",
                None,
            )
            .unwrap();
        let cq_id = cq["id"].as_str().unwrap();
        store
            .advance_client_quote("harbour", cq_id, "operator")
            .unwrap();
        store
            .advance_client_quote("harbour", cq_id, "operator")
            .unwrap();

        let vq1 = store
            .create_quotation(
                "harbour",
                "vendor",
                "MEP Bid A",
                "Kowloon MEP",
                "MEP",
                "01-MEP",
                "",
                500_000,
                "",
                None,
            )
            .unwrap();
        let vq2 = store
            .create_quotation(
                "harbour",
                "vendor",
                "MEP Bid B",
                "Other MEP",
                "MEP",
                "01-MEP",
                "",
                550_000,
                "",
                None,
            )
            .unwrap();
        store
            .award_vendor_quote("harbour", vq1["id"].as_str().unwrap(), "operator")
            .unwrap();

        let var = store
            .propose_variation(
                "harbour",
                "VO-04 Lighting",
                "01-MEP",
                50_000,
                40_000,
                Some("HTF-16"),
            )
            .unwrap();
        let flagged = store
            .create_invoice_or_bill(
                "harbour",
                "vendor_bill",
                "Claim 1",
                "Kowloon MEP",
                "01-MEP",
                None,
                200_000,
                "2026-12-08",
                false,
                true,
                "Over PO",
                None,
            )
            .unwrap();
        assert_eq!(flagged["status"], "flagged");
        // Flagged bill refuses approval until variation resolves mismatch.
        assert!(store
            .approve_vendor_bill("harbour", flagged["id"].as_str().unwrap(), "operator")
            .is_err());

        store
            .approve_variation(
                "harbour",
                var["id"].as_str().unwrap(),
                "operator",
                "owner UI",
            )
            .unwrap();
        store
            .approve_vendor_bill("harbour", flagged["id"].as_str().unwrap(), "operator")
            .unwrap();

        let summary = store.project_financials_summary("harbour").unwrap();
        assert_eq!(summary["kpis"]["contract_value_minor"], 1_050_000);
        assert_eq!(summary["kpis"]["revised_budget_minor"], 640_000);
        assert_eq!(summary["kpis"]["committed_minor"], 540_000);
        assert_eq!(summary["kpis"]["actual_minor"], 200_000);
        // Competing vendor quote was declined automatically.
        let vquotes = summary["vendor_quotes"].as_array().unwrap();
        let declined = vquotes.iter().find(|q| q["id"] == vq2["id"]).unwrap();
        assert_eq!(declined["status"], "declined");

        // Share link accepts client_signoff, returns url, and stores only SHA-256 hash.
        let link = store
            .create_share_link("harbour", "HTF-14", "client_signoff", 1, "operator")
            .unwrap();
        let raw_token = link["token"].as_str().unwrap();
        let url = link["url"].as_str().unwrap();
        assert!(url.contains(raw_token));
        assert_eq!(link["kind"], "client_signoff");
        let stored_hash: String = store
            .read_tx(|tx| {
                tx.query_row(
                    "SELECT token_sha256 FROM project_share_links WHERE id=?1",
                    params![link["id"].as_str().unwrap()],
                    |r| r.get(0),
                )
            })
            .unwrap();
        assert_ne!(stored_hash, raw_token);
        assert_eq!(stored_hash, token_digest(raw_token));
        store
            .revoke_share_link("harbour", link["id"].as_str().unwrap())
            .unwrap();
    }
}
