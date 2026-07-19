//! iCal calendar parser. Stores every VEVENT with its raw blob (lossless
//! export), and materializes recurring-event instances so the agenda can page
//! by plain date order. Handles: all-day VALUE=DATE events, UTC and TZID
//! datetimes, RRULE (DAILY/WEEKLY/MONTHLY/YEARLY with INTERVAL, COUNT, UNTIL,
//! BYDAY), EXDATE, and RECURRENCE-ID overrides.

use crate::ingest::{add_health, note, set_service_stats, ServiceCtx};
use crate::progress::Reporter;
use crate::source::SourcePool;
use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Utc, Weekday};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default, Clone)]
struct VEvent {
    uid: String,
    start: Option<i64>,
    end: Option<i64>,
    all_day: bool,
    summary: String,
    location: Option<String>,
    description: Option<String>,
    rrule: Option<String>,
    exdates: HashSet<i64>,
    recurrence_id: Option<i64>,
    raw: String,
}

fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !out.is_empty() {
            out.last_mut().unwrap().push_str(&line[1..]);
        } else {
            out.push(line.to_string());
        }
    }
    out
}

fn unescape(v: &str) -> String {
    v.replace("\\n", "\n")
        .replace("\\N", "\n")
        .replace("\\,", ",")
        .replace("\\;", ";")
        .replace("\\\\", "\\")
}

/// Parse an iCal date or datetime property value. Returns (unix_ts, all_day).
/// Naive local times and TZID values are treated as UTC — good enough for an
/// agenda listing (exact-hour fidelity needs a tz database; the raw blob keeps
/// everything lossless for export).
fn parse_ical_dt(value: &str) -> Option<(i64, bool)> {
    let v = value.trim();
    if v.len() == 8 && v.chars().all(|c| c.is_ascii_digit()) {
        let d = NaiveDate::parse_from_str(v, "%Y%m%d").ok()?;
        return Some((d.and_time(NaiveTime::MIN).and_utc().timestamp(), true));
    }
    let naive = if let Some(stripped) = v.strip_suffix('Z') {
        NaiveDateTime::parse_from_str(stripped, "%Y%m%dT%H%M%S").ok()?
    } else {
        NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok()?
    };
    Some((naive.and_utc().timestamp(), false))
}

fn parse_events(text: &str) -> Vec<VEvent> {
    let mut events = Vec::new();
    let mut current: Option<(VEvent, Vec<String>)> = None;
    for line in unfold(text) {
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("BEGIN:VEVENT") {
            current = Some((VEvent::default(), vec![line]));
            continue;
        }
        let Some((ev, raw)) = current.as_mut() else { continue };
        raw.push(line.clone());
        if upper.starts_with("END:VEVENT") {
            let (mut ev, raw) = current.take().unwrap();
            ev.raw = raw.join("\r\n");
            events.push(ev);
            continue;
        }
        let Some(colon) = line.find(':') else { continue };
        let (lhs, value) = line.split_at(colon);
        let value = &value[1..];
        let prop = lhs.split(';').next().unwrap_or("").to_ascii_uppercase();
        match prop.as_str() {
            "UID" => ev.uid = value.trim().to_string(),
            "DTSTART" => {
                if let Some((ts, all_day)) = parse_ical_dt(value) {
                    ev.start = Some(ts);
                    ev.all_day = all_day;
                }
            }
            "DTEND" => {
                if let Some((ts, _)) = parse_ical_dt(value) {
                    ev.end = Some(ts);
                }
            }
            "SUMMARY" => ev.summary = unescape(value.trim()),
            "LOCATION" => {
                let v = unescape(value.trim());
                if !v.is_empty() {
                    ev.location = Some(v);
                }
            }
            "DESCRIPTION" => {
                let v = unescape(value.trim());
                if !v.is_empty() {
                    ev.description = Some(v);
                }
            }
            "RRULE" => ev.rrule = Some(value.trim().to_string()),
            "EXDATE" => {
                for part in value.split(',') {
                    if let Some((ts, _)) = parse_ical_dt(part) {
                        ev.exdates.insert(ts);
                    }
                }
            }
            "RECURRENCE-ID" => {
                if let Some((ts, _)) = parse_ical_dt(value) {
                    ev.recurrence_id = Some(ts);
                }
            }
            _ => {}
        }
    }
    events
}

fn days_in_month(y: i32, m: u32) -> u32 {
    for d in (28..=31).rev() {
        if NaiveDate::from_ymd_opt(y, m, d).is_some() {
            return d;
        }
    }
    28
}

/// Day-of-month supporting negative offsets (-1 = last day).
fn monthday(y: i32, m: u32, md: i32) -> Option<NaiveDate> {
    if md > 0 {
        NaiveDate::from_ymd_opt(y, m, md as u32)
    } else if md < 0 {
        let last = days_in_month(y, m) as i32;
        let day = last + 1 + md; // md = -1 → last
        if day >= 1 {
            NaiveDate::from_ymd_opt(y, m, day as u32)
        } else {
            None
        }
    } else {
        None
    }
}

/// nth weekday of a month; n < 0 counts from the end (-1 = last such weekday).
fn nth_weekday_of_month(y: i32, m: u32, n: i32, wd: Weekday) -> Option<NaiveDate> {
    let last = days_in_month(y, m);
    let matching: Vec<NaiveDate> = (1..=last)
        .filter_map(|d| NaiveDate::from_ymd_opt(y, m, d))
        .filter(|d| d.weekday() == wd)
        .collect();
    if n > 0 {
        matching.get((n - 1) as usize).copied()
    } else if n < 0 {
        let idx = matching.len() as i32 + n;
        if idx >= 0 {
            matching.get(idx as usize).copied()
        } else {
            None
        }
    } else {
        None
    }
}

fn weekday_of(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

/// Expand an RRULE into instance start times (bounded).
fn expand_rrule(rrule: &str, dtstart: i64, horizon: i64, cap: usize) -> Vec<i64> {
    let mut parts: HashMap<String, String> = HashMap::new();
    for kv in rrule.split(';') {
        if let Some((k, v)) = kv.split_once('=') {
            parts.insert(k.to_ascii_uppercase(), v.to_string());
        }
    }
    let freq = parts.get("FREQ").cloned().unwrap_or_default();
    let interval: i64 = parts
        .get("INTERVAL")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    let count: Option<usize> = parts.get("COUNT").and_then(|v| v.parse().ok());
    // Instances are computed in DTSTART's clock base (TZID-local treated as
    // naive-UTC), but a Z-suffixed UNTIL is real UTC — the bases can differ by
    // up to a day. Slacken UNTIL by 24h so the final local-day occurrence is
    // never dropped (COUNT still bounds exactly; the raw blob stays lossless).
    let until: Option<i64> = parts
        .get("UNTIL")
        .and_then(|v| parse_ical_dt(v).map(|(t, _)| t + 86_399));
    let end_limit = until.unwrap_or(horizon).min(horizon);

    let start_dt = chrono::DateTime::<Utc>::from_timestamp(dtstart, 0)
        .unwrap_or_else(Utc::now)
        .naive_utc();
    let time = start_dt.time();
    let mut out: Vec<i64> = Vec::new();
    let max_n = count.unwrap_or(cap).min(cap);

    match freq.as_str() {
        "DAILY" => {
            let mut d = start_dt.date();
            while out.len() < max_n {
                let ts = d.and_time(time).and_utc().timestamp();
                if ts > end_limit {
                    break;
                }
                out.push(ts);
                d += Duration::days(interval);
            }
        }
        "WEEKLY" => {
            let bydays: Vec<Weekday> = parts
                .get("BYDAY")
                .map(|v| v.split(',').filter_map(weekday_of).collect())
                .unwrap_or_default();
            let bydays = if bydays.is_empty() {
                vec![start_dt.date().weekday()]
            } else {
                bydays
            };
            // Weeks start on WKST (Google emits WKST=SU); wrong anchoring puts
            // INTERVAL>1 occurrences in the wrong weeks.
            let wkst = parts
                .get("WKST")
                .and_then(|v| weekday_of(v))
                .unwrap_or(Weekday::Mon);
            let days_since_wkst = (7 + start_dt.date().weekday().num_days_from_monday() as i64
                - wkst.num_days_from_monday() as i64)
                % 7;
            let week_start = start_dt.date() - Duration::days(days_since_wkst);
            let mut wk = week_start;
            'outer: loop {
                for day_off in 0..7 {
                    let d = wk + Duration::days(day_off);
                    if !bydays.contains(&d.weekday()) {
                        continue;
                    }
                    let ts = d.and_time(time).and_utc().timestamp();
                    if ts < dtstart {
                        continue;
                    }
                    if ts > end_limit || out.len() >= max_n {
                        break 'outer;
                    }
                    out.push(ts);
                }
                wk += Duration::weeks(interval);
                if wk.and_time(time).and_utc().timestamp() > end_limit || out.len() >= max_n {
                    break;
                }
            }
        }
        "MONTHLY" => {
            // Supported: BYMONTHDAY lists incl. negative (−1 = last day) and
            // BYDAY nth-weekday ("2TU", "-1FR"). Wrong dates are worse than
            // fewer instances, so unsupported combos emit only dtstart.
            let bymonthdays: Vec<i32> = parts
                .get("BYMONTHDAY")
                .map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect())
                .unwrap_or_default();
            let byday_nth: Vec<(i32, Weekday)> = parts
                .get("BYDAY")
                .map(|v| {
                    v.split(',')
                        .filter_map(|x| {
                            let (num, wd) = x.split_at(x.len().saturating_sub(2));
                            let weekday = weekday_of(wd)?;
                            let n: i32 = if num.is_empty() { 0 } else { num.parse().ok()? };
                            Some((n, weekday))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if !byday_nth.is_empty() && byday_nth.iter().any(|(n, _)| *n == 0) {
                // BYDAY without an ordinal in MONTHLY (every such weekday) —
                // not modeled; keep just dtstart rather than invent dates.
                // (out already holds nothing; dtstart is pushed below.)
            } else {
                let mut y = start_dt.date().year();
                let mut m = start_dt.date().month() as i64;
                'months: while out.len() < max_n {
                    let mut month_dates: Vec<NaiveDate> = Vec::new();
                    if !byday_nth.is_empty() {
                        for (n, wd) in &byday_nth {
                            if let Some(d) = nth_weekday_of_month(y, m as u32, *n, *wd) {
                                month_dates.push(d);
                            }
                        }
                    } else if !bymonthdays.is_empty() {
                        for md in &bymonthdays {
                            if let Some(d) = monthday(y, m as u32, *md) {
                                month_dates.push(d);
                            }
                        }
                    } else if let Some(d) =
                        NaiveDate::from_ymd_opt(y, m as u32, start_dt.date().day())
                    {
                        month_dates.push(d);
                    }
                    month_dates.sort_unstable();
                    for d in month_dates {
                        let ts = d.and_time(time).and_utc().timestamp();
                        if ts > end_limit {
                            break 'months;
                        }
                        if ts >= dtstart && out.len() < max_n {
                            out.push(ts);
                        }
                    }
                    m += interval;
                    while m > 12 {
                        m -= 12;
                        y += 1;
                    }
                    if y > 2100 {
                        break;
                    }
                }
            }
        }
        "YEARLY" => {
            let mut y = start_dt.date().year();
            while out.len() < max_n {
                if let Some(d) = NaiveDate::from_ymd_opt(
                    y,
                    start_dt.date().month(),
                    start_dt.date().day(),
                ) {
                    let ts = d.and_time(time).and_utc().timestamp();
                    if ts > end_limit {
                        break;
                    }
                    if ts >= dtstart {
                        out.push(ts);
                    }
                }
                y += interval as i32;
                if y > 2100 {
                    break;
                }
            }
        }
        _ => {
            out.push(dtstart);
        }
    }
    if out.is_empty() {
        out.push(dtstart);
    }
    out
}

pub fn parse(
    conn: &mut Connection,
    pool: &SourcePool,
    rep: &Reporter,
    svc: &ServiceCtx,
) -> Result<()> {
    let like = format!("{}/%", svc.root_path.replace('%', "\\%").replace('_', "\\_"));
    let ics_files: Vec<(i64, i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, archive_id, entry_path, size FROM files
             WHERE is_dir = 0 AND entry_path LIKE ?1 ESCAPE '\\' AND LOWER(entry_path) LIKE '%.ics'",
        )?;
        let rows = stmt.query_map([&like], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect::<std::result::Result<_, _>>()?
    };

    // Expansion horizon: one year past "now" keeps future recurring events visible.
    let horizon = Utc::now().timestamp() + 366 * 86400;
    let mut n_events = 0i64;
    let mut n_recurring = 0i64;
    let mut total_size = 0i64;
    let (mut dmin, mut dmax): (Option<i64>, Option<i64>) = (None, None);

    for (i, (_file_id, archive_id, path, size)) in ics_files.iter().enumerate() {
        total_size += size;
        let cal_name = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".ics")
            .to_string();
        rep.send(
            "calendar",
            &cal_name,
            i as u64,
            ics_files.len() as u64,
            &format!("Reading {cal_name}…"),
        );
        let src = pool.get(*archive_id)?;
        let bytes = {
            let mut guard = src.lock().unwrap();
            guard.read_all(path)?
        };
        let text = String::from_utf8_lossy(crate::util::strip_bom(&bytes));
        let events = parse_events(&text);

        // Recurrence overrides: UID+RECURRENCE-ID replaces that instance.
        let mut overrides: HashMap<(String, i64), &VEvent> = HashMap::new();
        for ev in &events {
            if let (uid, Some(rid)) = (&ev.uid, ev.recurrence_id) {
                overrides.insert((uid.clone(), rid), ev);
            }
        }

        let tx = conn.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO events(calendar_name, uid, start, end, all_day, summary, location, description, rrule, is_recurring_instance, ical_blob)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            )?;
            for ev in &events {
                if ev.recurrence_id.is_some() {
                    continue; // written as part of its master's expansion below
                }
                let Some(start) = ev.start else { continue };
                let duration = ev.end.map(|e| e - start);
                if let Some(rrule) = &ev.rrule {
                    n_recurring += 1;
                    let instances = expand_rrule(rrule, start, horizon, 400);
                    for (k, inst_start) in instances.iter().enumerate() {
                        if ev.exdates.contains(inst_start) {
                            continue;
                        }
                        let o = overrides.get(&(ev.uid.clone(), *inst_start));
                        let (s2, e2, sum2, loc2, desc2) = match o {
                            Some(ov) => (
                                ov.start.unwrap_or(*inst_start),
                                ov.end,
                                ov.summary.clone(),
                                ov.location.clone(),
                                ov.description.clone(),
                            ),
                            None => (
                                *inst_start,
                                duration.map(|d| inst_start + d),
                                ev.summary.clone(),
                                ev.location.clone(),
                                ev.description.clone(),
                            ),
                        };
                        ins.execute(params![
                            cal_name,
                            ev.uid,
                            s2,
                            e2,
                            ev.all_day as i64,
                            sum2,
                            loc2,
                            desc2,
                            rrule,
                            1i64,
                            if k == 0 { Some(&ev.raw) } else { None }
                        ])?;
                        n_events += 1;
                        dmin = Some(dmin.map_or(s2, |m| m.min(s2)));
                        dmax = Some(dmax.map_or(s2, |m| m.max(s2)));
                    }
                } else {
                    ins.execute(params![
                        cal_name,
                        ev.uid,
                        start,
                        ev.end,
                        ev.all_day as i64,
                        ev.summary,
                        ev.location,
                        ev.description,
                        Option::<String>::None,
                        0i64,
                        ev.raw
                    ])?;
                    n_events += 1;
                    dmin = Some(dmin.map_or(start, |m| m.min(start)));
                    dmax = Some(dmax.map_or(start, |m| m.max(start)));
                }
            }
        }
        tx.commit()?;
    }

    set_service_stats(conn, svc.service_id, n_events, total_size, dmin, dmax)?;
    add_health(
        conn,
        svc.service_id,
        note(
            "good",
            format!(
                "{} calendar(s), {n_events} events ({n_recurring} recurring series expanded)",
                ics_files.len()
            ),
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_expands() {
        let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:x1\r\nDTSTART:20230103T100000Z\r\nDTEND:20230103T110000Z\r\nSUMMARY:Weekly sync\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:x2\r\nDTSTART;VALUE=DATE:20230101\r\nDTEND;VALUE=DATE:20230102\r\nSUMMARY:All day\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let evs = parse_events(ics);
        assert_eq!(evs.len(), 2);
        assert!(evs[1].all_day);
        let inst = expand_rrule("FREQ=WEEKLY;COUNT=3", evs[0].start.unwrap(), 2_000_000_000, 400);
        assert_eq!(inst.len(), 3);
        assert_eq!(inst[1] - inst[0], 7 * 86400);
    }

    #[test]
    fn monthly_expansion() {
        // Jan 31 monthly: Feb/short months skipped, not crashed.
        let start = NaiveDate::from_ymd_opt(2023, 1, 31)
            .unwrap()
            .and_time(NaiveTime::MIN)
            .and_utc()
            .timestamp();
        let inst = expand_rrule("FREQ=MONTHLY;COUNT=4", start, 2_000_000_000, 400);
        assert!(inst.len() >= 2);
    }
}
