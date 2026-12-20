//! CAD-1827: the host half of the CRM `crm-campaign-work/v1` contract.
//!
//! The CRM app owns the campaign work record and its read contract
//! (`docs/campaign-work-contract.md` in `favcrm/cadence-app-crm`). This
//! module is the host's rule adapter for it: value grammar, the pure
//! write application (revision, attribution, content binding), the
//! derived next decision and the caller-facing read shape. Persistence
//! lives in `crate::store::app_campaign_work`; nothing here touches a
//! file, a network, an actor or a clock.
//!
//! What this is not: no approval, send, publish, credential or effect
//! verb exists here. The record references a campaign and the content
//! revision the write saw; it never copies content, proposals, send
//! history or readiness. `next_decision` is derived from the recorded
//! lifecycle plus the caller's readiness answers — the host never
//! restates the CRM readiness chain, and a caller that cannot read the
//! chain passes `None` and gets no decision instead of a guess.
//!
//! Every value a caller receives is either recorded by this source or
//! named in `unavailable`. Forbidden and stale reads carry no recorded
//! values and no content facts: a refusal is a refusal, never a
//! fallback shape.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::wildcard_imports, clippy::unwrap_used))]

use serde_json::{json, Value};

use crate::error::{Error, Result};

pub mod read;
pub use read::{
    facts_json, identity, link, next_decision, read, Access, ReadInput, ReadinessFacts,
};

/// The capability a package declares in `needs.requires.contracts` to be
/// discovered as a campaign-work source. Discovery is by this contract,
/// never by an app name.
pub const CONTRACT_NAME: &str = "crm-campaign-work";
/// The one major this host serves.
pub const CONTRACT_MAJOR: u64 = 1;
/// The wire contract tag every reply carries.
pub const CONTRACT: &str = "crm-campaign-work/v1";

pub const ASSIGNEE_MAX: usize = 80;
pub const BLOCKED_REASON_MAX: usize = 200;
pub const CAMPAIGN_ID_MAX: usize = 128;

/// The recorded-value names a read can report as missing. Order is part
/// of the wire shape.
pub(crate) const UNRECORDED: [&str; 6] = [
    "assignee",
    "assigned_by",
    "assigned_at",
    "due_at",
    "status",
    "blocked_reason",
];

/// Lifecycle statuses the source accepts. `None` ("not recorded") is a
/// different fact from any status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkStatus {
    Planned,
    InProgress,
    Blocked,
    Done,
    Cancelled,
}

impl WorkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "planned" => Some(Self::Planned),
            "in_progress" => Some(Self::InProgress),
            "blocked" => Some(Self::Blocked),
            "done" => Some(Self::Done),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// One recorded work row, exactly as the contract serializes it.
/// `revision` is the write CAS token; `content_revision` is the content
/// revision the last accepted write saw, never a copy of the content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkRecord {
    pub revision: i64,
    pub content_revision: Option<i64>,
    pub assignee: Option<String>,
    pub assigned_by: Option<String>,
    /// ISO-8601 UTC instant.
    pub assigned_at: Option<String>,
    pub due_at: Option<String>,
    pub status: Option<WorkStatus>,
    pub blocked_reason: Option<String>,
    /// ISO-8601 UTC instant.
    pub updated_at: String,
}

impl WorkRecord {
    /// The CAS token a caller must echo: the current revision, or 0 when
    /// the campaign has no recorded row yet.
    pub fn cas_revision(row: Option<&WorkRecord>) -> i64 {
        row.map_or(0, |row| row.revision)
    }

    /// Recorded facts only — closed keys, no derivation.
    pub fn to_json(&self) -> Value {
        json!({
            "revision": self.revision,
            "content_revision": self.content_revision,
            "assignee": self.assignee,
            "assigned_by": self.assigned_by,
            "assigned_at": self.assigned_at,
            "due_at": self.due_at,
            "status": self.status.map(WorkStatus::as_str),
            "blocked_reason": self.blocked_reason,
            "updated_at": self.updated_at,
        })
    }
}

/// Who performed a write, and when. Both come from the authenticated
/// caller, never from request text.
#[derive(Clone, Debug)]
pub struct WorkAttribution {
    pub actor: String,
    /// ISO-8601 UTC instant.
    pub at: String,
}

/// One validated write patch. `None` leaves a value untouched;
/// `Some(None)` clears it; `Some(Some(_))` records it.
#[derive(Clone, Debug, Default)]
pub struct WorkPatch {
    pub assignee: Option<Option<String>>,
    pub due_at: Option<Option<String>>,
    pub status: Option<Option<WorkStatus>>,
    pub blocked_reason: Option<Option<String>>,
}

impl WorkPatch {
    pub fn is_empty(&self) -> bool {
        self.assignee.is_none()
            && self.due_at.is_none()
            && self.status.is_none()
            && self.blocked_reason.is_none()
    }

    /// Decode a closed `campaign-work.save` body (minus scope/revision).
    /// An unknown key, a wrongly typed value, or a body that changes
    /// nothing refuses here — before any store or transaction exists.
    pub fn from_body(body: &Value) -> Result<Self> {
        let fields = body
            .as_object()
            .ok_or_else(|| Error::rejected("campaign work save must be an object"))?;
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "assignee" | "due_at" | "status" | "blocked_reason"
            ) {
                return Err(Error::rejected(format!(
                    "campaign work save carries a forbidden field: {key}"
                )));
            }
        }
        let mut patch = WorkPatch::default();
        if let Some(value) = fields.get("assignee") {
            patch.assignee = Some(match value {
                Value::Null => None,
                Value::String(text) => {
                    check_assignee(text)?;
                    Some(text.clone())
                }
                _ => return Err(Error::rejected("An assignee is text or null.")),
            });
        }
        if let Some(value) = fields.get("due_at") {
            patch.due_at = Some(match value {
                Value::Null => None,
                Value::String(text) => {
                    check_due_at(text)?;
                    Some(text.clone())
                }
                _ => return Err(Error::rejected("A due date is text or null.")),
            });
        }
        if let Some(value) = fields.get("status") {
            patch.status = Some(match value {
                Value::Null => None,
                Value::String(text) => Some(check_work_status(text)?),
                _ => return Err(Error::rejected("A work status is text or null.")),
            });
        }
        if let Some(value) = fields.get("blocked_reason") {
            patch.blocked_reason = Some(match value {
                Value::Null => None,
                Value::String(text) => {
                    check_blocked_reason(text)?;
                    Some(text.clone())
                }
                _ => return Err(Error::rejected("A blocked reason is text or null.")),
            });
        }
        if patch.is_empty() {
            return Err(Error::rejected(
                "A campaign work save changes at least one value.",
            ));
        }
        Ok(patch)
    }
}

/// The content revision a work row is bound to. `digest` is the content
/// row's own digest — the host never recomputes it here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentFacts {
    pub revision: i64,
    pub digest: String,
}

/// The CRM campaign identity grammar (`[A-Za-z0-9_-]`, 1–128).
pub fn check_campaign_id(id: &str) -> Result<()> {
    let valid = !id.is_empty()
        && id.len() <= CAMPAIGN_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid {
        Ok(())
    } else {
        Err(Error::rejected(
            "campaign ID uses letters, digits, - and _ (1-128)",
        ))
    }
}

/// A recorded claim is one trimmed plain line: bounded, no markup, no
/// control characters. The same shape the campaign name uses.
fn check_plain_line(value: &str, max: usize, what: &str) -> Result<()> {
    let forbidden = value
        .chars()
        .any(|c| matches!(c, '<' | '>' | '`' | '{' | '}') || (c as u32) <= 0x1f || c == '\u{7f}');
    // The app bounds the UTF-16 length; match it rather than a code-point
    // count so both sides refuse the same value.
    let too_long = value.encode_utf16().count() > max;
    if value.is_empty() || too_long || value.trim() != value || forbidden {
        return Err(Error::rejected(format!(
            "{what} must be plain text of 1-{max} characters."
        )));
    }
    Ok(())
}

pub fn check_assignee(value: &str) -> Result<()> {
    check_plain_line(value, ASSIGNEE_MAX, "An assignee")
}

pub fn check_blocked_reason(value: &str) -> Result<()> {
    check_plain_line(value, BLOCKED_REASON_MAX, "A blocked reason")
}

pub fn check_work_status(value: &str) -> Result<WorkStatus> {
    WorkStatus::parse(value).ok_or_else(|| {
        Error::rejected("A work status is planned, in_progress, blocked, done or cancelled.")
    })
}

/// A due date is a calendar day, not an instant: `YYYY-MM-DD` naming a
/// real day. A roll-over like `2026-02-30` refuses instead of becoming a
/// different day in some other timezone.
pub fn check_due_at(value: &str) -> Result<()> {
    let valid = match value.as_bytes() {
        [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] => {
            let digits = |bytes: &[u8]| bytes.iter().all(u8::is_ascii_digit);
            if digits(&[*y0, *y1, *y2, *y3, *m0, *m1, *d0, *d1]) && value.len() == 10 {
                let year: i32 = value[0..4].parse().unwrap_or(0);
                let month: u32 = value[5..7].parse().unwrap_or(0);
                let day: u32 = value[8..10].parse().unwrap_or(0);
                (1900..=2999).contains(&year)
                    && (1..=12).contains(&month)
                    && day >= 1
                    && day <= days_in_month(year, month)
            } else {
                false
            }
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(Error::rejected(
            "A due date is a real calendar day written YYYY-MM-DD.",
        ))
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 0,
    }
}

/// ISO-8601 UTC instants are the only timestamps this source records.
pub fn is_instant(value: &str) -> bool {
    value.ends_with('Z') && chrono::DateTime::parse_from_rfc3339(value).is_ok()
}

/// Format a stored epoch-seconds value as the wire instant
/// (`YYYY-MM-DDTHH:MM:SS.sssZ`). A stored value whose instant is not
/// representable refuses rather than reporting a different time.
pub fn instant(epoch: f64) -> Result<String> {
    let millis = (epoch * 1000.0).round();
    if !millis.is_finite() || millis.abs() > i64::MAX as f64 {
        return Err(Error::internal("campaign work timestamp is out of range"));
    }
    let stamp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis as i64)
        .ok_or_else(|| Error::internal("campaign work timestamp is out of range"))?;
    Ok(stamp.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Apply one validated patch to the current row. Pure: the store's
/// transaction wraps it.
///
/// - every accepted write increments `revision` and stamps `updated_at`;
/// - a changed assignee (including clearing it) records who did it and
///   when, so provenance always names the last assignment decision;
/// - leaving `blocked` clears the blocked reason, so a resumption never
///   keeps stale block text;
/// - `content_revision` re-binds the row to what the write saw, and
///   `None` keeps the previous binding.
pub fn apply(
    current: Option<WorkRecord>,
    patch: &WorkPatch,
    attribution: &WorkAttribution,
    content_revision: Option<i64>,
) -> Result<WorkRecord> {
    check_plain_line(&attribution.actor, ASSIGNEE_MAX, "The writing actor")?;
    if !is_instant(&attribution.at) {
        return Err(Error::rejected("The write time is not an instant."));
    }
    if content_revision.is_some_and(|revision| revision < 1) {
        return Err(Error::rejected("The content revision is invalid."));
    }
    // The decode already checked these; re-checking here keeps the pure
    // application self-defending for any other caller.
    if let Some(Some(assignee)) = &patch.assignee {
        check_assignee(assignee)?;
    }
    if let Some(Some(due_at)) = &patch.due_at {
        check_due_at(due_at)?;
    }
    if let Some(Some(reason)) = &patch.blocked_reason {
        check_blocked_reason(reason)?;
    }
    let mut next = match current {
        None => WorkRecord {
            revision: 0,
            content_revision,
            assignee: None,
            assigned_by: None,
            assigned_at: None,
            due_at: None,
            status: None,
            blocked_reason: None,
            updated_at: attribution.at.clone(),
        },
        Some(row) => WorkRecord {
            content_revision: content_revision.or(row.content_revision),
            ..row
        },
    };
    if let Some(assignee) = &patch.assignee {
        if assignee.as_deref() != next.assignee.as_deref() {
            next.assignee = assignee.clone();
            next.assigned_by = Some(attribution.actor.clone());
            next.assigned_at = Some(attribution.at.clone());
        } else {
            next.assignee = assignee.clone();
        }
    }
    if let Some(due_at) = &patch.due_at {
        next.due_at = due_at.clone();
    }
    if let Some(status) = patch.status {
        next.status = status;
        if status != Some(WorkStatus::Blocked) {
            next.blocked_reason = None;
        }
    }
    if let Some(reason) = &patch.blocked_reason {
        // The contract refuses a non-null reason unless *this request* says
        // blocked: inheriting the row's current status would let a
        // reason-only write through without the status the client must send
        // (and the panel sends it deliberately on a reason-only edit).
        if reason.is_some() && patch.status != Some(Some(WorkStatus::Blocked)) {
            return Err(Error::rejected(
                "A blocked reason needs the blocked status.",
            ));
        }
        next.blocked_reason = reason.clone();
    }
    next.revision += 1;
    next.updated_at = attribution.at.clone();
    Ok(next)
}
