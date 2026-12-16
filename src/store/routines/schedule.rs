//! Cron parsing, timezone resolution, due-instant calculation, and field validators.

use chrono::{Datelike, TimeZone, Timelike};
use chrono_tz::Tz;

use super::{Routine, MIN_INTERVAL_MINS};
use crate::error::{Error, Result};

#[derive(Debug, Clone)]
pub(super) struct ParsedCron {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    dom: Option<Vec<u32>>,
    months: Option<Vec<u32>>,
    dow: Option<Vec<u32>>,
}

fn parse_cron_field(spec: &str, min: u32, max: u32, allow_sun_7: bool) -> Result<Option<Vec<u32>>> {
    if spec == "*" {
        return Ok(None);
    }
    let mut values = std::collections::BTreeSet::new();
    for part in spec.split(',') {
        if part.is_empty() {
            return Err(Error::rejected(format!("invalid cron field '{spec}'")));
        }
        let (range_str, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let s: u32 = rhs
                    .parse()
                    .map_err(|_| Error::rejected(format!("invalid cron step in '{spec}'")))?;
                if s == 0 {
                    return Err(Error::rejected("cron step must be >= 1"));
                }
                (lhs, s)
            }
            None => (part, 1),
        };
        let (start, end) = if range_str == "*" {
            (min, max)
        } else if let Some((a, b)) = range_str.split_once('-') {
            let start: u32 = a
                .parse()
                .map_err(|_| Error::rejected(format!("invalid cron number in '{spec}'")))?;
            let end: u32 = b
                .parse()
                .map_err(|_| Error::rejected(format!("invalid cron number in '{spec}'")))?;
            (start, end)
        } else {
            let single: u32 = range_str
                .parse()
                .map_err(|_| Error::rejected(format!("invalid cron number in '{spec}'")))?;
            (single, single)
        };
        let cap = if allow_sun_7 { 7 } else { max };
        if start < min || end > cap || start > end {
            return Err(Error::rejected(format!(
                "cron value out of range ({min}..={max}) in '{spec}'"
            )));
        }
        let mut cur = start;
        while cur <= end {
            let normalized = if allow_sun_7 && cur == 7 { 0 } else { cur };
            values.insert(normalized);
            cur += step;
        }
    }
    if values.is_empty() {
        return Err(Error::rejected(format!("empty cron field '{spec}'")));
    }
    Ok(Some(values.into_iter().collect()))
}

pub(super) fn parse_cron_checked(expr: &str) -> Result<(ParsedCron, i64)> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(Error::rejected(
            "cron expression must have 5 fields: '<min> <hour> <dom> <month> <dow>'",
        ));
    }
    let minutes_opt = parse_cron_field(fields[0], 0, 59, false)?;
    let hours_opt = parse_cron_field(fields[1], 0, 23, false)?;
    let dom = parse_cron_field(fields[2], 1, 31, false)?;
    let months = parse_cron_field(fields[3], 1, 12, false)?;
    let dow = parse_cron_field(fields[4], 0, 6, true)?;

    let minutes: Vec<u32> = minutes_opt.unwrap_or_else(|| (0..=59).collect());
    let hours: Vec<u32> = hours_opt.unwrap_or_else(|| (0..=23).collect());

    // Enforce minimum 15-minute gap across matching slots within a day/wraparound.
    if minutes.len() > 1 {
        let mut min_gap = 60u32;
        for pair in minutes.windows(2) {
            min_gap = min_gap.min(pair[1] - pair[0]);
        }
        if hours.len() > 1 {
            // Check wraparound from last minute of hour H to first minute of hour H+1
            let adjacent_hours = hours.windows(2).any(|w| w[1] - w[0] == 1)
                || (hours.first() == Some(&0) && hours.last() == Some(&23));
            if adjacent_hours {
                let wrap = (60 - minutes.last().copied().unwrap_or(0))
                    + minutes.first().copied().unwrap_or(0);
                min_gap = min_gap.min(wrap);
            }
        }
        if i64::from(min_gap) < MIN_INTERVAL_MINS {
            return Err(Error::rejected(format!(
                "recurring schedule interval must be at least {MIN_INTERVAL_MINS} minutes"
            )));
        }
        return Ok((
            ParsedCron {
                minutes,
                hours,
                dom,
                months,
                dow,
            },
            i64::from(min_gap),
        ));
    }

    let derived_mins = if hours.len() == 24 {
        60
    } else if hours.len() > 1 {
        let mut hour_gap = 24u32;
        for pair in hours.windows(2) {
            hour_gap = hour_gap.min(pair[1] - pair[0]);
        }
        i64::from(hour_gap) * 60
    } else {
        1440
    };

    Ok((
        ParsedCron {
            minutes,
            hours,
            dom,
            months,
            dow,
        },
        derived_mins,
    ))
}

const DAY_NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// The longest borrowed prefix at complete scalars within a JS string limit.
pub fn utf16_prefix(text: &str, mut remaining: usize) -> &str {
    // UTF-8 needs at least as many bytes as UTF-16 needs code units.
    if text.len() <= remaining {
        return text;
    }
    for (offset, ch) in text.char_indices() {
        let width = ch.len_utf16();
        if width > remaining {
            return &text[..offset];
        }
        remaining -= width;
    }
    text
}

/// CAD-2402: a plain summary of a routine's trigger for an app, capped at
/// 300 UTF-16 units. A schedule is written in its own zone, which is the
/// company zone unless the routine names another.
/// Examples: "Weekdays at 09:00 (Asia/Hong_Kong)", "Every 15 min",
/// "When <event>".
pub fn schedule_text(routine: &Routine, company: Tz) -> String {
    const MAX: usize = 300;
    if routine.trigger_kind == "event" {
        return match routine.event_source.as_deref().filter(|s| !s.is_empty()) {
            Some(event) => {
                const PREFIX: &str = "When ";
                let event = utf16_prefix(event, MAX - PREFIX.len());
                let mut text = String::with_capacity(PREFIX.len() + event.len());
                text.push_str(PREFIX);
                text.push_str(event);
                text
            }
            None => "When an event arrives".to_string(),
        };
    }
    let mut text = if let Some(mins) = routine.interval_mins {
        if mins >= 60 && mins % 60 == 0 {
            format!("Every {} h", mins / 60)
        } else {
            format!("Every {mins} min")
        }
    } else if let Some(expr) = routine.cron.as_deref() {
        let zone = routine
            .timezone
            .as_deref()
            .and_then(|name| name.trim().parse::<Tz>().ok())
            .unwrap_or(company);
        format!("{} ({})", cron_text(expr), zone.name())
    } else {
        "No schedule".to_string()
    };
    text.truncate(utf16_prefix(&text, MAX).len());
    text
}

fn cron_text(expr: &str) -> String {
    let Ok((cron, _)) = parse_cron_checked(expr) else {
        return "On a schedule".to_string();
    };
    let days = match (&cron.dom, &cron.months, &cron.dow) {
        (None, None, None) => "Daily".to_string(),
        (None, None, Some(dow)) if dow.as_slice() == [1, 2, 3, 4, 5] => "Weekdays".to_string(),
        (None, None, Some(dow)) => dow
            .iter()
            .filter_map(|d| DAY_NAMES.get(*d as usize).copied())
            .collect::<Vec<_>>()
            .join(", "),
        (Some(dom), None, None) => format!(
            "Monthly on day {}",
            dom.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        _ => return "On a custom schedule".to_string(),
    };
    let mut times = Vec::new();
    for hour in &cron.hours {
        for minute in &cron.minutes {
            times.push(format!("{hour:02}:{minute:02}"));
        }
    }
    if times.len() > 4 {
        format!("{days}, several times a day")
    } else {
        format!("{days} at {}", times.join(", "))
    }
}

pub fn parse_iana_timezone(tz: &str) -> Result<Tz> {
    let trimmed = tz.trim();
    if trimmed.is_empty() {
        return Err(Error::rejected(
            "recurring schedule requires an explicit IANA timezone (for example 'UTC' or 'Asia/Hong_Kong')",
        ));
    }
    trimmed.parse::<Tz>().map_err(|_| {
        Error::rejected(format!(
            "invalid IANA timezone '{trimmed}'; expected a named zone like 'UTC' or 'America/New_York'"
        ))
    })
}

pub fn next_due_instant(
    cron: Option<&str>,
    interval_mins: Option<i64>,
    timezone: &str,
    after_epoch: i64,
) -> Result<i64> {
    let tz = parse_iana_timezone(timezone)?;
    if let Some(expr) = cron {
        let (parsed, _) = parse_cron_checked(expr)?;
        // Search minute-by-minute from the next whole minute up to 370 days ahead.
        let start_min = after_epoch.div_euclid(60) + 1;
        for offset in 0..(370 * 1440i64) {
            let candidate = (start_min + offset) * 60;
            let Some(dt_utc) = chrono::DateTime::from_timestamp(candidate, 0) else {
                break;
            };
            let local = dt_utc.with_timezone(&tz);
            if let Some(ref months) = parsed.months {
                if !months.contains(&local.month()) {
                    continue;
                }
            }
            match (&parsed.dom, &parsed.dow) {
                (Some(doms), Some(dows)) => {
                    let w = local.weekday().num_days_from_sunday();
                    if !doms.contains(&local.day()) && !dows.contains(&w) {
                        continue;
                    }
                }
                (Some(doms), None) => {
                    if !doms.contains(&local.day()) {
                        continue;
                    }
                }
                (None, Some(dows)) => {
                    let w = local.weekday().num_days_from_sunday();
                    if !dows.contains(&w) {
                        continue;
                    }
                }
                (None, None) => {}
            }
            if !parsed.hours.contains(&local.hour()) {
                continue;
            }
            if !parsed.minutes.contains(&local.minute()) {
                continue;
            }
            return Ok(candidate);
        }
        return Err(Error::rejected(
            "cron expression has no matching instant within the next year",
        ));
    }

    let mins = interval_mins.ok_or_else(|| {
        Error::rejected("schedule requires either 'cron' or 'interval_mins' (>= 15)")
    })?;
    if mins < MIN_INTERVAL_MINS {
        return Err(Error::rejected(format!(
            "recurring schedule interval must be at least {MIN_INTERVAL_MINS} minutes"
        )));
    }
    let step = mins * 60;
    let aligned = ((after_epoch / step) + 1) * step;
    // Touch `tz` to validate local conversion works cleanly.
    let _ = tz.timestamp_opt(aligned, 0);
    Ok(aligned)
}

pub(super) fn validate_schedule_fields(
    trigger_kind: &str,
    cron: Option<&str>,
    interval_mins: Option<i64>,
    timezone: Option<&str>,
    event_source: Option<&str>,
    now_epoch: i64,
) -> Result<(Option<i64>, Option<i64>)> {
    match trigger_kind {
        "schedule" => {
            let tz = timezone.ok_or_else(|| {
                Error::rejected("recurring schedule requires an explicit IANA 'timezone'")
            })?;
            parse_iana_timezone(tz)?;
            let effective_interval = match (cron, interval_mins) {
                (Some(expr), explicit) => {
                    let (_, derived) = parse_cron_checked(expr)?;
                    if let Some(mins) = explicit {
                        if mins < MIN_INTERVAL_MINS {
                            return Err(Error::rejected(format!(
                                "recurring schedule interval must be at least {MIN_INTERVAL_MINS} minutes"
                            )));
                        }
                        Some(mins)
                    } else {
                        Some(derived)
                    }
                }
                (None, Some(mins)) => {
                    if mins < MIN_INTERVAL_MINS {
                        return Err(Error::rejected(format!(
                            "recurring schedule interval must be at least {MIN_INTERVAL_MINS} minutes"
                        )));
                    }
                    Some(mins)
                }
                (None, None) => {
                    return Err(Error::rejected(
                        "recurring schedule requires 'cron' or 'interval_mins' (>= 15)",
                    ))
                }
            };
            let next = next_due_instant(cron, effective_interval, tz, now_epoch)?;
            Ok((effective_interval, Some(next)))
        }
        "event" => {
            let src = event_source
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    Error::rejected("event routine requires a non-empty 'event_source'")
                })?;
            if src.len() > 128 {
                return Err(Error::rejected("event_source is too long"));
            }
            Ok((None, None))
        }
        _ => Err(Error::rejected(
            "routine 'trigger_kind' must be 'schedule' or 'event'",
        )),
    }
}

pub(super) fn validate_target_fields(
    target_kind: &str,
    markdown_path: Option<&str>,
    script_path: Option<&str>,
) -> Result<()> {
    match target_kind {
        "markdown" => {
            if markdown_path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                return Err(Error::rejected(
                    "markdown routine requires a versioned 'markdown_path' ('wiki:...' or 'workflows/...')",
                ));
            }
            if script_path.is_some() {
                return Err(Error::rejected(
                    "markdown routine must not set 'script_path' (use 'script_then_markdown')",
                ));
            }
        }
        "script" => {
            if script_path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                return Err(Error::rejected("script routine requires 'script_path'"));
            }
            if markdown_path.is_some() {
                return Err(Error::rejected(
                    "script routine must not set 'markdown_path' (use 'script_then_markdown')",
                ));
            }
        }
        "script_then_markdown" => {
            if script_path
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
                || markdown_path
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
            {
                return Err(Error::rejected(
                    "script_then_markdown routine requires both 'script_path' and 'markdown_path'",
                ));
            }
        }
        _ => {
            return Err(Error::rejected(
                "routine 'target_kind' must be 'markdown', 'script', or 'script_then_markdown'",
            ))
        }
    }
    Ok(())
}
