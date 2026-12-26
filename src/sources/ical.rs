//! iCalendar feeds (a Google calendar's private iCal address, or any other .ics URL).
//!
//! A small parser of its own: VEVENTs with DTSTART/DTEND/DURATION, SUMMARY, STATUS, the
//! recurrence rules Google writes (DAILY/WEEKLY/MONTHLY/YEARLY with INTERVAL, COUNT, UNTIL,
//! BYDAY, BYMONTHDAY, BYMONTH), EXDATE and RECURRENCE-ID overrides. Occurrences are
//! expanded for a window of days and converted to the schedule's time zone.

use anyhow::{anyhow, Result};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Weekday};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// One calendar entry on one day (a multi-day event appears on each of its days).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CalEvent {
    pub date: NaiveDate,
    /// "HH:MM" on the day the event starts; None for all-day entries and continued days.
    pub start: Option<String>,
    /// "HH:MM" on the day it ends.
    pub end: Option<String>,
    pub all_day: bool,
    /// Day n of m for multi-day events (1-based); (1, 1) otherwise.
    pub day_of: (u32, u32),
    pub title: String,
    pub calendar: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Zone {
    Floating,
    Utc,
    Tz(Tz),
}

/// A DTSTART-like value: a date, or a wall-clock time in a zone.
#[derive(Clone, Copy, Debug)]
struct Stamp {
    dt: NaiveDateTime,
    all_day: bool,
    zone: Zone,
}

impl Stamp {
    fn parse(params: &str, value: &str) -> Option<Stamp> {
        let tzid = params.split(';').find_map(|p| p.strip_prefix("TZID=")).map(|t| t.trim_matches('"'));
        let value = value.trim();
        if params.contains("VALUE=DATE") && !params.contains("VALUE=DATE-TIME") || value.len() == 8 {
            let d = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?;
            return Some(Stamp { dt: d.and_hms_opt(0, 0, 0)?, all_day: true, zone: Zone::Floating });
        }
        let utc = value.ends_with('Z');
        let dt = NaiveDateTime::parse_from_str(value.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
        let zone = if utc {
            Zone::Utc
        } else {
            match tzid.and_then(|t| t.parse::<Tz>().ok().or_else(|| windows_zone(t))) {
                Some(z) => Zone::Tz(z),
                None => Zone::Floating,
            }
        };
        Some(Stamp { dt, all_day: false, zone })
    }

    /// The wall-clock moment in the schedule's zone.
    fn local(&self, tz: Tz) -> NaiveDateTime {
        match self.zone {
            Zone::Floating => self.dt,
            Zone::Utc => chrono::Utc.from_utc_datetime(&self.dt).with_timezone(&tz).naive_local(),
            Zone::Tz(z) => match z.from_local_datetime(&self.dt).earliest() {
                Some(t) => t.with_timezone(&tz).naive_local(),
                None => self.dt,
            },
        }
    }
}

/// The few Windows zone names Outlook feeds use.
fn windows_zone(name: &str) -> Option<Tz> {
    match name {
        "W. Europe Standard Time" | "Central Europe Standard Time" | "Romance Standard Time" | "Central European Standard Time" => {
            Some(chrono_tz::Europe::Berlin)
        }
        "GMT Standard Time" => Some(chrono_tz::Europe::London),
        "UTC" => Some(chrono_tz::UTC),
        _ => None,
    }
}

#[derive(Debug, Default)]
struct Rule {
    freq: String,
    interval: i64,
    count: Option<usize>,
    until: Option<NaiveDateTime>,
    /// (ordinal like -1 or 2, or 0 for none; weekday)
    byday: Vec<(i32, Weekday)>,
    bymonthday: Vec<i32>,
    bymonth: Vec<u32>,
}

fn weekday(s: &str) -> Option<Weekday> {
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

impl Rule {
    fn parse(s: &str) -> Rule {
        let mut r = Rule { interval: 1, ..Default::default() };
        for part in s.split(';') {
            let Some((k, v)) = part.split_once('=') else { continue };
            match k {
                "FREQ" => r.freq = v.to_string(),
                "INTERVAL" => r.interval = v.parse().unwrap_or(1).max(1),
                "COUNT" => r.count = v.parse().ok(),
                "UNTIL" => {
                    r.until = NaiveDateTime::parse_from_str(v.trim_end_matches('Z'), "%Y%m%dT%H%M%S")
                        .ok()
                        .or_else(|| NaiveDate::parse_from_str(v, "%Y%m%d").ok().and_then(|d| d.and_hms_opt(23, 59, 59)))
                }
                "BYDAY" => {
                    for d in v.split(',') {
                        let split = d.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(0);
                        let ord = d[..split].parse().unwrap_or(0);
                        if let Some(w) = weekday(&d[split..]) {
                            r.byday.push((ord, w));
                        }
                    }
                }
                "BYMONTHDAY" => r.bymonthday = v.split(',').filter_map(|x| x.parse().ok()).collect(),
                "BYMONTH" => r.bymonth = v.split(',').filter_map(|x| x.parse().ok()).collect(),
                _ => {}
            }
        }
        r
    }
}

/// The dates in a month matching the rule's BYDAY/BYMONTHDAY, else the start's day of month.
fn month_dates(year: i32, month: u32, r: &Rule, start: NaiveDate) -> Vec<NaiveDate> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let days_in = {
        let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1) } else { NaiveDate::from_ymd_opt(year, month + 1, 1) }.unwrap();
        (next - first).num_days() as u32
    };
    let mut out = vec![];
    if !r.bymonthday.is_empty() {
        for &md in &r.bymonthday {
            let d = if md > 0 { md as u32 } else { (days_in as i32 + 1 + md).max(1) as u32 };
            if let Some(x) = NaiveDate::from_ymd_opt(year, month, d) {
                out.push(x);
            }
        }
    } else if !r.byday.is_empty() {
        for &(ord, wd) in &r.byday {
            let all: Vec<NaiveDate> = (1..=days_in).filter_map(|d| NaiveDate::from_ymd_opt(year, month, d)).filter(|x| x.weekday() == wd).collect();
            match ord {
                0 => out.extend(all),
                n if n > 0 => out.extend(all.get(n as usize - 1)),
                n => out.extend(all.len().checked_sub((-n) as usize).and_then(|i| all.get(i))),
            }
        }
    } else if let Some(x) = NaiveDate::from_ymd_opt(year, month, start.day()) {
        out.push(x);
    }
    out.sort();
    out.dedup();
    out
}

/// All occurrence start times (wall clock, in the event's zone) up to `end`.
fn occurrences(start: NaiveDateTime, r: &Rule, end: NaiveDateTime) -> Vec<NaiveDateTime> {
    let mut out = vec![];
    let time = start.time();
    let max = r.count.unwrap_or(usize::MAX);
    let push = |d: NaiveDate, out: &mut Vec<NaiveDateTime>| -> bool {
        let dt = d.and_time(time);
        if dt < start {
            return true;
        }
        if dt > end || r.until.is_some_and(|u| dt > u) || out.len() >= max {
            return false;
        }
        out.push(dt);
        true
    };
    let sd = start.date();
    let mut guard = 0;
    match r.freq.as_str() {
        "DAILY" => {
            let mut d = sd;
            while push(d, &mut out) && guard < 100_000 {
                d += Duration::days(r.interval);
                guard += 1;
            }
        }
        "WEEKLY" => {
            let days: Vec<Weekday> = if r.byday.is_empty() { vec![sd.weekday()] } else { r.byday.iter().map(|x| x.1).collect() };
            let mut week = sd - Duration::days(sd.weekday().num_days_from_monday() as i64);
            'outer: while guard < 100_000 {
                let mut dates: Vec<NaiveDate> = days.iter().map(|w| week + Duration::days(w.num_days_from_monday() as i64)).collect();
                dates.sort();
                for d in dates {
                    if !push(d, &mut out) {
                        break 'outer;
                    }
                }
                week += Duration::weeks(r.interval);
                guard += 1;
            }
        }
        "MONTHLY" => {
            let (mut y, mut m) = (sd.year(), sd.month());
            'outer: while guard < 100_000 {
                for d in month_dates(y, m, r, sd) {
                    if !push(d, &mut out) {
                        break 'outer;
                    }
                }
                let mm = m as i64 - 1 + r.interval;
                y += (mm / 12) as i32;
                m = (mm % 12) as u32 + 1;
                guard += 1;
            }
        }
        "YEARLY" => {
            let mut y = sd.year();
            'outer: while guard < 10_000 {
                let months: Vec<u32> = if r.bymonth.is_empty() { vec![sd.month()] } else { r.bymonth.clone() };
                for m in months {
                    let dates = if r.byday.is_empty() && r.bymonthday.is_empty() {
                        NaiveDate::from_ymd_opt(y, m, sd.day()).into_iter().collect()
                    } else {
                        month_dates(y, m, r, sd)
                    };
                    for d in dates {
                        if !push(d, &mut out) {
                            break 'outer;
                        }
                    }
                }
                y += r.interval as i32;
                guard += 1;
            }
        }
        _ => out.push(start),
    }
    out
}

/// Lines with folding undone.
fn unfold(ics: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in ics.split('\n') {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(last) = out.last_mut() {
                last.push_str(rest);
                continue;
            }
        }
        out.push(line.to_string());
    }
    out
}

fn unescape(s: &str) -> String {
    s.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

#[derive(Debug, Default)]
struct VEvent {
    uid: String,
    summary: String,
    start: Option<Stamp>,
    end: Option<Stamp>,
    duration: Option<Duration>,
    rrule: Option<Rule>,
    exdates: Vec<NaiveDateTime>,
    recurrence_id: Option<Stamp>,
    cancelled: bool,
}

fn parse_duration(s: &str) -> Option<Duration> {
    // P1D, PT1H30M, P2W, -P1D
    let neg = s.starts_with('-');
    let s = s.trim_start_matches(['-', '+']).strip_prefix('P')?;
    let (mut secs, mut num) = (0i64, 0i64);
    for c in s.chars() {
        match c {
            '0'..='9' => num = num * 10 + c.to_digit(10)? as i64,
            'W' => secs += num * 7 * 86400,
            'D' => secs += num * 86400,
            'H' => secs += num * 3600,
            'M' => secs += num * 60,
            'S' => secs += num,
            'T' => {}
            _ => return None,
        }
        if c != 'T' && !c.is_ascii_digit() {
            num = 0;
        }
    }
    Some(Duration::seconds(if neg { -secs } else { secs }))
}

fn parse_events(ics: &str) -> Vec<VEvent> {
    let mut events = vec![];
    let mut cur: Option<VEvent> = None;
    let mut depth = 0; // inside VALARM etc.
    for line in unfold(ics) {
        let Some((head, value)) = line.split_once(':') else { continue };
        let (name, params) = head.split_once(';').map(|(n, p)| (n, p)).unwrap_or((head, ""));
        match (name, cur.as_mut()) {
            ("BEGIN", None) if value == "VEVENT" => cur = Some(VEvent::default()),
            ("BEGIN", Some(_)) => depth += 1,
            ("END", Some(_)) if depth > 0 => depth -= 1,
            ("END", Some(_)) if value == "VEVENT" => events.extend(cur.take()),
            (_, Some(e)) if depth == 0 => match name {
                "UID" => e.uid = value.to_string(),
                "SUMMARY" => e.summary = unescape(value),
                "DTSTART" => e.start = Stamp::parse(params, value),
                "DTEND" => e.end = Stamp::parse(params, value),
                "DURATION" => e.duration = parse_duration(value),
                "RRULE" => e.rrule = Some(Rule::parse(value)),
                "EXDATE" => e.exdates.extend(value.split(',').filter_map(|v| Stamp::parse(params, v)).map(|s| s.dt)),
                "RECURRENCE-ID" => e.recurrence_id = Stamp::parse(params, value),
                "STATUS" => e.cancelled = value.eq_ignore_ascii_case("CANCELLED"),
                _ => {}
            },
            _ => {}
        }
    }
    events
}

/// A feed's address as fetched: `webcal://` is https.
pub fn address(url: &str) -> String {
    url.trim().replacen("webcal://", "https://", 1)
}

/// Fetches a feed. Google's private addresses redirect once; the client follows, every hop
/// within the reach of the address as entered (`guard`).
pub fn fetch(url: &str) -> Result<String> {
    let url = address(url);
    let c = super::registry::Client::link(&url);
    let got = fetch_with(&c, &url);
    for (from, to) in c.moved() {
        tracing::info!("calendar: {from} sends on to {to}");
    }
    got
}

/// `fetch` through a client made for this address.
pub fn fetch_with(c: &super::registry::Client, url: &str) -> Result<String> {
    let url = address(url);
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(anyhow!(tr!("The address must start with https://.", "Die Adresse muss mit https:// beginnen.")));
    }
    let body = c.read(&url)?;
    if !body.contains("BEGIN:VCALENDAR") {
        return Err(anyhow!(tr!("This is not a calendar in iCal format.", "Das ist kein Kalender im iCal-Format.")));
    }
    Ok(body)
}

/// The feed's own name (X-WR-CALNAME), as Google writes it.
pub fn calendar_name(ics: &str) -> Option<String> {
    unfold(ics).iter().find_map(|l| l.strip_prefix("X-WR-CALNAME").and_then(|r| r.split_once(':')).map(|(_, v)| unescape(v))).filter(|n| !n.trim().is_empty())
}

/// The entries of a feed for each day from `from` to `to` (inclusive), in the zone `tz`.
pub fn events(ics: &str, calendar: &str, tz: Tz, from: NaiveDate, to: NaiveDate) -> Result<Vec<CalEvent>> {
    if !ics.contains("BEGIN:VCALENDAR") {
        return Err(anyhow!(tr!("no iCal content", "kein iCal-Inhalt")));
    }
    let all = parse_events(ics);
    // overrides: (uid, original wall-clock start) → replaced
    let overridden: HashSet<(String, NaiveDateTime)> = all.iter().filter_map(|e| e.recurrence_id.map(|r| (e.uid.clone(), r.dt))).collect();
    let window_end = (to + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap();
    let mut out = vec![];
    let mut seen: HashMap<(String, NaiveDateTime), ()> = HashMap::new();
    for e in &all {
        if e.cancelled {
            continue;
        }
        let Some(start) = e.start else { continue };
        let dur = match (e.end, e.duration) {
            (Some(end), _) => end.dt - start.dt,
            (None, Some(d)) => d,
            (None, None) => Duration::days(if start.all_day { 1 } else { 0 }),
        };
        let dur = if start.all_day { dur.max(Duration::days(1)) } else { dur.max(Duration::zero()) };
        let starts: Vec<NaiveDateTime> = match &e.rrule {
            Some(r) => occurrences(start.dt, r, window_end + Duration::days(60)), // recurrences in the event's zone
            None => vec![start.dt],
        };
        for s in starts {
            if e.rrule.is_some() {
                if e.exdates.iter().any(|x| *x == s || (start.all_day && x.date() == s.date())) || overridden.contains(&(e.uid.clone(), s)) {
                    continue;
                }
            }
            if seen.insert((e.uid.clone(), s), ()).is_some() {
                continue;
            }
            let st = Stamp { dt: s, ..start };
            let local_start = st.local(tz);
            let local_end = Stamp { dt: s + dur, ..start }.local(tz);
            // the days this occurrence touches
            let first = local_start.date();
            let mut last = local_end.date();
            if local_end.time() == NaiveTime::MIN && local_end > local_start {
                last -= Duration::days(1); // ends at midnight: not on that day
            }
            if last < first {
                last = first;
            }
            if last < from || first > to {
                continue;
            }
            let n = (last - first).num_days() as u32 + 1;
            let mut d = first.max(from);
            while d <= last.min(to) {
                let i = (d - first).num_days() as u32 + 1;
                out.push(CalEvent {
                    date: d,
                    start: (!start.all_day && i == 1).then(|| local_start.format("%H:%M").to_string()),
                    end: (!start.all_day && i == n && dur > Duration::zero()).then(|| local_end.format("%H:%M").to_string()),
                    all_day: start.all_day,
                    day_of: (i, n),
                    title: e.summary.clone(),
                    calendar: calendar.to_string(),
                });
                d += Duration::days(1);
            }
        }
    }
    out.sort_by(|a, b| (a.date, a.all_day.then_some(0).unwrap_or(1), &a.start, &a.title).cmp(&(b.date, b.all_day.then_some(0).unwrap_or(1), &b.start, &b.title)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART;TZID=Europe/Berlin:20260105T183000\r\nDTEND;TZID=Europe/Berlin:20260105T200000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,TH\r\nEXDATE;TZID=Europe/Berlin:20261224T183000\r\nSUMMARY:Chor\r\nUID:a\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;TZID=Europe/Berlin:20261221T183000\r\nDTEND;TZID=Europe/Berlin:20261221T190000\r\nRECURRENCE-ID;TZID=Europe/Berlin:20261221T183000\r\nSUMMARY:Chor (kurz)\r\nUID:a\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20261223\r\nDTEND;VALUE=DATE:20261226\r\nSUMMARY:Oma zu Besuch\r\nUID:b\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART:20261222T110000Z\r\nDTEND:20261222T113000Z\r\nSUMMARY:Zahnarzt\r\nUID:c\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nDTSTART;VALUE=DATE:20260115\r\nRRULE:FREQ=MONTHLY;BYDAY=3TH\r\nSUMMARY:Elternstammtisch\r\nUID:d\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn expands_the_week() {
        let ev = events(ICS, "Familie", chrono_tz::Europe::Berlin, d("2026-12-21"), d("2026-12-27")).unwrap();
        let titles: Vec<String> = ev.iter().map(|e| format!("{} {} {}", e.date, e.start.clone().unwrap_or("-".into()), e.title)).collect();
        assert_eq!(
            titles,
            vec![
                "2026-12-21 18:30 Chor (kurz)", // override replaces the Monday occurrence
                "2026-12-22 12:00 Zahnarzt",   // UTC → Berlin winter time
                "2026-12-23 - Oma zu Besuch",
                "2026-12-24 - Oma zu Besuch", // Thursday choir is an EXDATE
                "2026-12-25 - Oma zu Besuch", // DTEND 26th exclusive
            ]
        );
        assert_eq!(ev[2].day_of, (1, 3));
        // January: third Thursday
        let jan = events(ICS, "F", chrono_tz::Europe::Berlin, d("2027-01-01"), d("2027-01-31")).unwrap();
        assert!(jan.iter().any(|e| e.title == "Elternstammtisch" && e.date == d("2027-01-21")));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("PT1H30M"), Some(Duration::minutes(90)));
        assert_eq!(parse_duration("P2D"), Some(Duration::days(2)));
    }
}
