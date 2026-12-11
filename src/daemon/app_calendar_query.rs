//! CAD-2379: the `calendar.query` screen operation, a read over the
//! workspace's dated items so an installed app can show them without reading
//! another app's records.
//!
//! The reply is exactly `{entries, zone, sources}`. An entry carries a source,
//! an id, a title, a state, `needs_you`, and exactly one of `starts_at` (a UTC
//! instant) or `date` (an all-day `YYYY-MM-DD`). Titles carry no caption,
//! message text, customer list or recipient: a post is "Instagram post", a
//! routine is its own name, a due date is its own title. Each source is read
//! on its own; one that fails is reported `ok: false` and the others still
//! return, and nothing here widens what the caller could already see.
//!
//! Sources: social publish intents (`post`), routine slots and their runs
//! (`routine`), project milestone target dates and campaign work due dates
//! (`task`, all-day on the due date only). WhatsApp scheduled broadcasts
//! (`crm`) are not readable host-side without calling the remote door, so
//! `crm` is not attempted and is absent from `sources`.

use super::app_screen_services_rpc::ScreenServiceProof;
use super::Shared;
use crate::error::{Error, Result};
use crate::issue::work::{self, MilestoneStatus};
use crate::store::app_campaign_work::CampaignDue;
use crate::store::routines::{next_due_instant, utf16_prefix, Routine, RoutineRun};
use crate::store::social_publish::CalendarIntent;
use chrono::{NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

/// The widest window a call may ask for.
pub(super) const SPAN_MAX_DAYS: i64 = 62;
/// Entries one source may return. Three sources stay under the app parser's
/// 2000-entry reply bound; a source over this fails instead of truncating.
const SOURCE_MAX: usize = 600;
/// The reply bound the consuming app parser enforces.
const ENTRIES_MAX: usize = 2000;
/// A claimed post whose outcome is still unknown this long after its time.
const STALE_POST_SECS: i64 = 3600;
const TITLE_MAX: usize = 300;
const ID_MAX: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Window {
    pub from: NaiveDate,
    pub to: NaiveDate,
}

/// `YYYY-MM-DD` exactly: four, two and two digits, a real calendar day.
fn parse_day(text: &str) -> Result<NaiveDate> {
    let b = text.as_bytes();
    let shaped = b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    let bad = || Error::rejected("a calendar date is a real day written YYYY-MM-DD");
    if !shaped {
        return Err(bad());
    }
    NaiveDate::from_ymd_opt(
        text[0..4].parse().map_err(|_| bad())?,
        text[5..7].parse().map_err(|_| bad())?,
        text[8..10].parse().map_err(|_| bad())?,
    )
    .ok_or_else(bad)
}

/// The half-open window `[from, to)`: `to` after `from`, at most
/// [`SPAN_MAX_DAYS`] days.
pub(super) fn parse_window(from: &str, to: &str) -> Result<Window> {
    let (from, to) = (parse_day(from)?, parse_day(to)?);
    let span = (to - from).num_days();
    if span < 1 {
        return Err(Error::rejected("calendar `to` must be after `from`"));
    }
    if span > SPAN_MAX_DAYS {
        return Err(Error::rejected(format!(
            "a calendar window is at most {SPAN_MAX_DAYS} days"
        )));
    }
    Ok(Window { from, to })
}

/// The instant a day starts in `zone`. A midnight the zone skips falls to the
/// next valid instant after it; the last resort is UTC midnight.
fn day_start(zone: Tz, day: NaiveDate) -> i64 {
    let midnight = day.and_hms_opt(0, 0, 0).expect("midnight exists");
    match zone.from_local_datetime(&midnight) {
        chrono::LocalResult::Single(t) => t.timestamp(),
        chrono::LocalResult::Ambiguous(first, _) => first.timestamp(),
        chrono::LocalResult::None => zone
            .from_local_datetime(&(midnight + chrono::Duration::hours(1)))
            .earliest()
            .map_or_else(|| midnight.and_utc().timestamp(), |t| t.timestamp()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum When {
    At(i64),
    Day(NaiveDate),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    source: &'static str,
    id: String,
    when: When,
    title: String,
    state: String,
    needs_you: bool,
}

/// An id in the app parser's alphabet, whatever the stored parts hold.
fn entry_id(parts: &[&str]) -> String {
    let joined = parts.join(":");
    let mut id: String = joined
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '@' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    id.truncate(ID_MAX);
    id
}

/// A state in the app parser's alphabet: a lowercase word of `a-z0-9_-`.
fn state_word(raw: &str) -> String {
    let mut word: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if !word.starts_with(|c: char| c.is_ascii_lowercase()) {
        word.insert(0, 'x');
    }
    word.truncate(64);
    word
}

fn title_of<'a>(raw: &'a str, fallback: &'a str) -> &'a str {
    let trimmed = raw.trim();
    let text = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    utf16_prefix(text, TITLE_MAX)
}

impl Entry {
    fn to_json(&self) -> Value {
        let mut value = json!({
            "source": self.source,
            "id": self.id,
            "title": self.title,
            "state": self.state,
            "needs_you": self.needs_you,
        });
        match &self.when {
            When::At(epoch) => {
                value["starts_at"] = json!(chrono::DateTime::from_timestamp(*epoch, 0)
                    .unwrap_or_default()
                    .format("%Y-%m-%dT%H:%M:%SZ")
                    .to_string());
            }
            When::Day(day) => value["date"] = json!(day.format("%Y-%m-%d").to_string()),
        }
        value
    }

    fn sort_key(&self, zone: Tz) -> (i64, &str) {
        let at = match &self.when {
            When::At(epoch) => *epoch,
            When::Day(day) => day_start(zone, *day),
        };
        (at, self.id.as_str())
    }
}

/// One source's outcome: what it returned and whether it read cleanly.
pub(super) struct SourceResult {
    source: &'static str,
    entries: Vec<Entry>,
    ok: bool,
}

impl SourceResult {
    fn from_result(source: &'static str, result: Result<Vec<Entry>>) -> Self {
        match result {
            Ok(entries) if entries.len() <= SOURCE_MAX => Self {
                source,
                entries,
                ok: true,
            },
            // Over its bound the source is reported failed and returns
            // nothing, instead of silently dropping the rest.
            Ok(_) | Err(_) => Self {
                source,
                entries: Vec::new(),
                ok: false,
            },
        }
    }
}

/// The reply: `{entries, zone, sources}` and nothing else. Entries sort by
/// time then id; a source that would push the reply past the bound the app
/// enforces is reported failed instead.
pub(super) fn assemble(zone: Tz, results: Vec<SourceResult>) -> Value {
    let mut entries: Vec<Entry> = Vec::new();
    let mut sources = Vec::new();
    for result in results {
        let fits = entries.len() + result.entries.len() <= ENTRIES_MAX;
        let ok = result.ok && fits;
        if fits {
            entries.extend(result.entries);
        }
        sources.push(json!({"source": result.source, "ok": ok}));
    }
    entries.sort_by(|a, b| a.sort_key(zone).cmp(&b.sort_key(zone)));
    json!({
        "entries": entries.iter().map(Entry::to_json).collect::<Vec<_>>(),
        "zone": zone.name(),
        "sources": sources,
    })
}

/// Publish intents as `post` entries. The title names the network only.
/// `needs_you` is a held post, and a claimed post whose outcome is still
/// unknown long after its time (`uncertain`).
pub(super) fn post_entries(rows: &[CalendarIntent], now: i64) -> Vec<Entry> {
    rows.iter()
        .map(|row| {
            let (state, needs_you) = match row.state.as_str() {
                "queued" => ("scheduled", false),
                "processing" if now - row.due_epoch > STALE_POST_SECS => ("uncertain", true),
                "processing" => ("publishing", false),
                "posted" => ("published", false),
                "refused" => ("refused", false),
                "held" => ("held", true),
                _ => ("unknown", false),
            };
            let title = match row.toolkit.as_str() {
                "instagram" => "Instagram post",
                "facebook" => "Facebook post",
                _ => "Social post",
            };
            Entry {
                source: "post",
                id: entry_id(&["post", &row.intent_id]),
                when: When::At(row.due_epoch),
                title: title.to_string(),
                state: state.to_string(),
                needs_you,
            }
        })
        .collect()
}

/// One routine with the facts its entries need.
pub(super) struct RoutineFacts {
    pub routine: Routine,
    pub thread_live: bool,
}

/// Most slots a routine may put in one day and still be shown per slot.
const SLOTS_PER_DAY_MAX: usize = 4;
/// A hard stop on one routine's expansion; far above any 62-day schedule
/// the engine admits at its 15-minute floor.
const SLOTS_EXPAND_MAX: usize = 10_000;

/// Every slot strictly after `after` and before `to`, oldest first.
fn slots_between(routine: &Routine, after: i64, to: i64) -> Vec<i64> {
    let zone = routine.timezone.as_deref().unwrap_or("UTC");
    let mut out = Vec::new();
    let mut after = after;
    // `next_due_instant` answers strictly after its argument. An error (no
    // instant in the next year, an invalid schedule) ends the expansion.
    while let Ok(slot) =
        next_due_instant(routine.cron.as_deref(), routine.interval_mins, zone, after)
    {
        if slot >= to || out.len() >= SLOTS_EXPAND_MAX {
            break;
        }
        out.push(slot);
        after = slot;
    }
    out
}

fn local_day(zone: Tz, epoch: i64) -> NaiveDate {
    chrono::DateTime::from_timestamp(epoch, 0)
        .unwrap_or_default()
        .with_timezone(&zone)
        .date_naive()
}

/// The title suffix of a routine that fires more than
/// [`SLOTS_PER_DAY_MAX`] times in a day, else `None`. Judged from the
/// schedule alone (two days from the window start), not from what is left
/// of the window, so a past window collapses the same way.
fn frequent_suffix(routine: &Routine, zone: Tz, from: i64) -> Option<String> {
    if routine.trigger_kind != "schedule" {
        return None;
    }
    let probe = slots_between(routine, from - 1, from + 2 * 86_400);
    let mut per_day: BTreeMap<NaiveDate, usize> = BTreeMap::new();
    for slot in probe {
        *per_day.entry(local_day(zone, slot)).or_default() += 1;
    }
    if per_day.values().all(|n| *n <= SLOTS_PER_DAY_MAX) {
        return None;
    }
    Some(match (routine.cron.as_deref(), routine.interval_mins) {
        (None, Some(mins)) => format!("every {mins} min"),
        _ => "several times a day".to_string(),
    })
}

/// How bad a run's state is for the day's summary: failed or skipped beats
/// ran, and ran beats planned.
fn state_rank(state: &str) -> u8 {
    if state.starts_with("fail") || state.starts_with("skipped") || state.contains("error") {
        3
    } else if state == "scheduled" || state == "repoint_required" {
        1
    } else {
        2
    }
}

/// Routine slots and runs in `[from, to)` as `routine` entries. A run in the
/// window is its recorded state; a future slot in a routine that is on (or
/// waiting for a new thread) is expanded from its cron or interval in the
/// routine's own zone and takes its run's place when one exists at that
/// instant. `needs_you` is a routine whose thread is gone (`repoint_required`).
/// A routine that fires more than four times a day is one all-day entry per
/// day instead (title `<name> · every N min` or `· several times a day`),
/// whose state is the worst of that day's runs and planned slots. A schedule
/// the engine cannot expand adds no slots; it is not a failed source. Past
/// either the raw history or projected-entry bound the whole source fails.
pub(super) fn routine_entries(
    routines: &[RoutineFacts],
    runs: &[RoutineRun],
    from: i64,
    to: i64,
    now: i64,
) -> Result<Vec<Entry>> {
    // The history read includes one sentinel row past the budget. Collapsing
    // a busy routine into days must not turn incomplete history into success.
    if runs.len() > SOURCE_MAX {
        return Err(Error::rejected("routine runs exceed the calendar bound"));
    }

    let mut out = Vec::new();
    for facts in routines {
        let routine = &facts.routine;
        let zone: Tz = routine
            .timezone
            .as_deref()
            .and_then(|name| name.parse().ok())
            .unwrap_or(Tz::UTC);
        let repoint = routine.status == "repoint_required"
            || (routine.destination_thread.is_some() && !facts.thread_live);
        let live = routine.trigger_kind == "schedule" && (routine.status == "on" || repoint);
        let mine: Vec<&RoutineRun> = runs.iter().filter(|r| r.routine_id == routine.id).collect();
        let upcoming = if live {
            slots_between(routine, (from - 1).max(now), to)
        } else {
            Vec::new()
        };
        let planned = if repoint {
            "repoint_required"
        } else {
            "scheduled"
        };
        let title = title_of(&routine.name, "Routine");
        if let Some(suffix) = frequent_suffix(routine, zone, from) {
            // (rank, state, has a planned slot) of each local day.
            let mut days: BTreeMap<NaiveDate, (u8, String, bool)> = BTreeMap::new();
            let mut note = |day: NaiveDate, state: &str, is_plan: bool| {
                let rank = state_rank(state);
                let slot = days.entry(day).or_insert((0, String::new(), false));
                if rank > slot.0 {
                    slot.0 = rank;
                    slot.1 = state.to_string();
                }
                slot.2 |= is_plan;
            };
            for run in &mine {
                note(
                    local_day(zone, run.due_instant),
                    &state_word(&run.state),
                    false,
                );
            }
            for slot in &upcoming {
                note(local_day(zone, *slot), planned, true);
            }
            let mut title = format!("{title} · {suffix}");
            title.truncate(utf16_prefix(&title, TITLE_MAX).len());
            for (day, (_, state, has_plan)) in days {
                out.push(Entry {
                    source: "routine",
                    id: entry_id(&["routine", &routine.id, "day", &day.to_string()]),
                    when: When::Day(day),
                    title: title.clone(),
                    state,
                    needs_you: repoint && has_plan,
                });
            }
        } else {
            let mut seen: HashSet<i64> = HashSet::new();
            for run in &mine {
                seen.insert(run.due_instant);
                out.push(Entry {
                    source: "routine",
                    id: entry_id(&["routine", &routine.id, &run.due_instant.to_string()]),
                    when: When::At(run.due_instant),
                    title: title.to_owned(),
                    state: state_word(&run.state),
                    needs_you: false,
                });
            }
            for slot in upcoming.into_iter().filter(|s| !seen.contains(s)) {
                out.push(Entry {
                    source: "routine",
                    id: entry_id(&["routine", &routine.id, &slot.to_string()]),
                    when: When::At(slot),
                    title: title.to_owned(),
                    state: planned.to_string(),
                    needs_you: repoint,
                });
            }
        }
        if out.len() > SOURCE_MAX {
            return Err(Error::rejected("routine entries exceed the calendar bound"));
        }
    }
    Ok(out)
}

/// A milestone's target date as an all-day `task`, on that day only. The start
/// date is not shown; a cancelled milestone is not a due item.
pub(super) fn milestone_entries(
    milestones: &[(String, work::Milestone)],
    window: Window,
) -> Vec<Entry> {
    milestones
        .iter()
        .filter(|(_, m)| m.status != MilestoneStatus::Cancelled)
        .filter_map(|(project, m)| {
            let day = parse_day(m.target_date.as_deref()?).ok()?;
            (window.from <= day && day < window.to).then(|| Entry {
                source: "task",
                id: entry_id(&["milestone", project, &m.id]),
                when: When::Day(day),
                title: title_of(m.title.as_deref().unwrap_or(""), &m.id).to_owned(),
                state: m.status.as_str().to_string(),
                needs_you: false,
            })
        })
        .collect()
}

/// Campaign work due dates as all-day `task` entries on the due date only.
pub(super) fn campaign_entries(install: &str, rows: &[CampaignDue]) -> Vec<Entry> {
    rows.iter()
        .filter(|row| row.status.as_deref() != Some("cancelled"))
        .filter_map(|row| {
            let day = parse_day(&row.due_at).ok()?;
            Some(Entry {
                source: "task",
                id: entry_id(&["campaign", install, &row.context_id, &row.campaign_id]),
                when: When::Day(day),
                title: title_of(row.name.as_deref().unwrap_or(""), &row.campaign_id).to_owned(),
                state: state_word(row.status.as_deref().unwrap_or("planned")),
                needs_you: false,
            })
        })
        .collect()
}

impl Shared {
    /// The reply for one admitted `calendar.query` call. The caller has
    /// already proved the live mount, the approved bundle and that the
    /// package declares the operation.
    pub(super) fn screen_calendar_query(
        &self,
        proof: &ScreenServiceProof,
        params: &Value,
    ) -> Result<Value> {
        let text = |key: &str| params.get(key).and_then(Value::as_str).unwrap_or("");
        let window = parse_window(text("from"), text("to"))?;
        // The company zone: the owner's setting, else the first social
        // connection's zone, else UTC (CAD-2378).
        let zone: Tz = self
            .store
            .company_zone()
            .map(|(zone, _)| zone)
            .unwrap_or(Tz::UTC);
        let (from, to) = (day_start(zone, window.from), day_start(zone, window.to));
        let now = Utc::now().timestamp();

        let mut results = vec![SourceResult::from_result(
            "post",
            self.store
                .social_publish_calendar(from, to, SOURCE_MAX + 1)
                .map(|rows| post_entries(&rows, now)),
        )];
        // Routines are an operator surface: their native read admits the
        // operator or the master only. Only an operator's call attempts the
        // source (CAD-2717); for anyone else it is absent from `sources`
        // rather than reported failed.
        if proof.is_operator() {
            results.push(SourceResult::from_result(
                "routine",
                self.calendar_routines(from, to, now),
            ));
        }
        results.push(self.calendar_tasks(proof, window));
        Ok(assemble(zone, results))
    }

    fn calendar_routines(&self, from: i64, to: i64, now: i64) -> Result<Vec<Entry>> {
        let mut facts = Vec::new();
        for routine in self.store.routine_list(None)? {
            let thread_live = self
                .store
                .destination_thread_live(routine.destination_thread.as_deref())?;
            facts.push(RoutineFacts {
                routine,
                thread_live,
            });
        }
        let runs = self.store.routine_runs_between(from, to, SOURCE_MAX + 1)?;
        routine_entries(&facts, &runs, from, to, now)
    }

    /// `task`: project milestones the caller may read, and campaign work due
    /// dates of the live sources. A half that cannot be read marks the source
    /// failed while the other half still returns.
    fn calendar_tasks(&self, proof: &ScreenServiceProof, window: Window) -> SourceResult {
        let mut entries = Vec::new();
        let mut ok = true;
        match self.calendar_milestones(proof, window) {
            Ok(found) => entries.extend(found),
            Err(_) => ok = false,
        }
        match self.calendar_campaign_work(window) {
            Ok((found, complete)) => {
                entries.extend(found);
                ok &= complete;
            }
            Err(_) => ok = false,
        }
        let mut result = SourceResult::from_result("task", Ok(entries));
        result.ok &= ok;
        result
    }

    fn calendar_milestones(
        &self,
        proof: &ScreenServiceProof,
        window: Window,
    ) -> Result<Vec<Entry>> {
        let pm = self.pm_at(&self.pm_dir()?)?;
        // The same project policy every other read applies; a project the
        // caller may not read contributes nothing.
        let readable = crate::project_policy::readable(&pm, proof.policy_actor());
        let mut found = Vec::new();
        for key in &readable {
            let (config, _) = work::load_config_or_default(&pm.dir, key);
            found.extend(config.milestones.into_iter().map(|m| (key.clone(), m)));
        }
        Ok(milestone_entries(&found, window))
    }

    /// The due dates of every live campaign-work source's live contexts, and
    /// whether the inventory was complete (a package that could not be
    /// inspected leaves it partial).
    fn calendar_campaign_work(&self, window: Window) -> Result<(Vec<Entry>, bool)> {
        let inventory = self.campaign_work_inventory()?;
        let mut complete = inventory["state"] == "ok";
        let (from, to) = (
            window.from.format("%Y-%m-%d").to_string(),
            window.to.format("%Y-%m-%d").to_string(),
        );
        let mut entries = Vec::new();
        for source in inventory["sources"].as_array().into_iter().flatten() {
            let Some(install) = source["install_id"].as_str() else {
                continue;
            };
            let live: HashSet<&str> = source["contexts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            // Read-only: a missing record file is no work, never a new file.
            let rows = match crate::store::app_records::RecordStore::open_readonly(
                &self.state_dir,
                install,
            ) {
                Ok(Some(records)) => records.app_campaign_work_due(&from, &to, SOURCE_MAX + 1),
                Ok(None) => continue,
                Err(_) => {
                    complete = false;
                    continue;
                }
            };
            match rows {
                Ok(rows) => {
                    let rows: Vec<CampaignDue> = rows
                        .into_iter()
                        .filter(|row| live.contains(row.context_id.as_str()))
                        .collect();
                    entries.extend(campaign_entries(install, &rows));
                }
                Err(_) => complete = false,
            }
        }
        Ok((entries, complete))
    }
}

#[cfg(test)]
#[path = "app_calendar_query/tests.rs"]
mod tests;
