//! The information sources behind the layouts in `info`: weather (Open-Meteo), the adults'
//! calendars (iCal feeds) and the children's timetables (WebUntis).
//!
//! Fetching and showing are kept apart: `refresh` pulls what is due into the `info_cache`
//! table (the last good data stays when a fetch fails), `day_data` turns the cache into a
//! `DayData` for one day. Pictures carry a hash of that data in their render key, so a
//! changed timetable makes a new picture and nothing else does.

pub mod github;
pub mod guard;
pub mod ical;
pub mod registry;
pub mod untis;
pub mod waste;
pub mod ski;
pub mod weather;

use anyhow::Result;
use chrono::{Duration, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::Tz;
use serde::Serialize;

use crate::db::{now, Db};
use crate::holidays;
use crate::i18n::{self, Lang};
use crate::info::{self, DayData, Event, Kid, Lesson, Status, Weather};
use crate::settings::{Settings, Trip, UntisKid};

pub const WEATHER: &str = "weather";
pub const CALENDAR: &str = "calendar";
pub const UNTIS: &str = "untis";

/// How long cached data is good for.
const WEATHER_TTL: i64 = 60 * 60;
const CALENDAR_TTL: i64 = 30 * 60;
/// The holiday's weather: far ahead it changes slowly.
const TRIP_TTL: i64 = 3 * 60 * 60;
/// Open-Meteo's longest forecast.
const TRIP_DAYS: u32 = 16;
/// How far ahead calendars are read: four weeks, so the next pickup of every bin is known.
const CAL_DAYS: i64 = 28;
/// Untis: at the fetch time, then every four hours until the evening.
const UNTIS_REPEAT_H: i64 = 4;
/// After a failed fetch, try again this much later.
const RETRY_S: i64 = 15 * 60;

/// Without the guard: only the WebUntis school search still uses it (#68). Like the guarded
/// agents it ignores a proxy from the environment.
pub fn agent() -> ureq::Agent {
    ureq::config::Config::builder()
        .proxy(None)
        .timeout_global(Some(std::time::Duration::from_secs(25)))
        .http_status_as_error(false) // WebUntis sends its JSON errors with a 404
        .user_agent(concat!("rahmen/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// The host of an address, for messages: path and query can hold a secret (calendar links).
pub fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    host.rsplit_once('@').map_or(host, |(_, h)| h)
}

/// A text with every address in it cut down to scheme and host.
pub fn without_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = [rest.find("http://"), rest.find("https://")].into_iter().flatten().min() {
        let end = rest[at..].find(|c: char| c.is_whitespace() || ['"', '\'', '<', '>', ')', ']', '„', '“', '”'].contains(&c)).map_or(rest.len(), |e| at + e);
        let url = &rest[at..end];
        let scheme = &url[..url.find("://").map_or(0, |i| i + 3)];
        out.push_str(&rest[..at]);
        out.push_str(scheme);
        out.push_str(host_of(url));
        if url.len() > scheme.len() + host_of(url).len() + 1 {
            out.push_str("/…");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod address_tests {
    use super::*;

    #[test]
    fn messages_name_the_host_only() {
        assert_eq!(host_of("https://calendar.google.com/calendar/ical/x%40group/private-abc/basic.ics"), "calendar.google.com");
        assert_eq!(host_of("https://user:pw@cam.example:8080/snap.jpg?key=1"), "cam.example:8080");
        assert_eq!(without_paths("HTTP 404 from https://a.example/secret/x.ics then http://b.example and “https://c.example/y?k=1”."), "HTTP 404 from https://a.example/… then http://b.example and “https://c.example/…”.");
        assert_eq!(without_paths("nothing here"), "nothing here");
    }
}

fn short_hash(s: &str) -> String {
    sha1_smol::Sha1::from(s).digest().to_string()[..10].to_string()
}

pub fn cal_key(url: &str) -> String {
    short_hash(url.trim())
}

pub fn ski_key(url: &str) -> String {
    format!("ski-{}", short_hash(url.trim()))
}

/// The forecast of a trip's place (by place, so trips to the same place share it).
pub fn trip_key(t: &Trip) -> String {
    format!("trip-{}", short_hash(&format!("{:.3},{:.3}", t.lat, t.lon)))
}

/// The sea temperature at a trip's place (empty inland).
pub fn sea_key(t: &Trip) -> String {
    format!("trip-sea-{}", short_hash(&format!("{:.3},{:.3}", t.lat, t.lon)))
}

pub fn kid_key(k: &UntisKid) -> String {
    short_hash(&format!("{}|{}|{}", k.server.trim(), k.school.trim(), k.user.trim()))
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceStatus {
    pub source: &'static str,
    pub key: String,
    pub label: String,
    pub fetched_at: Option<i64>,
    pub ok_at: Option<i64>,
    pub error: Option<String>,
    /// A short summary of what the cache holds ("3 Tage", "12 Termine", "27 Stunden").
    pub summary: String,
}

fn stale(db: &Db, source: &str, key: &str, ttl: i64, force: bool) -> bool {
    if force {
        return true;
    }
    match db.cache_get(source, key) {
        None => true,
        Some(r) => {
            let t = now();
            match (r.ok_at, r.error.is_some()) {
                (_, true) => r.fetched_at + RETRY_S <= t,
                (Some(ok), _) => ok + ttl <= t,
                (None, _) => true,
            }
        }
    }
}

/// Untis is due at the day's fetch time and every few hours after it, until a fetch succeeds.
fn untis_due(db: &Db, key: &str, s: &Settings, tz: Tz, force: bool) -> bool {
    if force {
        return true;
    }
    let row = db.cache_get(UNTIS, key);
    let t = now();
    let Some(row) = row else { return true };
    if row.error.is_some() && row.fetched_at + RETRY_S > t {
        return false; // failed a moment ago: wait
    }
    let Some(ok) = row.ok_at else { return true };
    let fetch_time = NaiveTime::parse_from_str(&s.info.untis.fetch_time, "%H:%M").unwrap_or_else(|_| NaiveTime::from_hms_opt(6, 0, 0).unwrap());
    let today = tz.timestamp_opt(t, 0).unwrap().date_naive();
    let anchors = (0..4).filter_map(|i| {
        let at = fetch_time.overflowing_add_signed(Duration::hours(i * UNTIS_REPEAT_H)).0;
        if i > 0 && at < fetch_time {
            return None; // wrapped past midnight
        }
        tz.from_local_datetime(&today.and_time(at)).earliest().map(|d| d.timestamp())
    });
    anchors.into_iter().any(|a| ok < a && a <= t)
}

/// The weather: here, at the second place, and at the next holiday with the sea there.
pub static WEATHER_FEED: registry::Feed = registry::Feed {
    source: WEATHER,
    hosts: registry::Hosts::Fixed(weather::HOSTS),
    instances: |s, today| {
        let i = &s.info;
        let tz = s.schedule.timezone.as_str();
        let at = |kind: &str, lat: f64, lon: f64, model: &str, days: u32| serde_json::json!({ "kind": kind, "lat": lat, "lon": lon, "tz": tz, "model": model, "days": days }).as_object().cloned().unwrap_or_default();
        let mut out = vec![];
        if i.weather.configured() {
            out.push(registry::Instance { key: "forecast".into(), label: trh!("Weather", "Wetter"), every: WEATHER_TTL, config: at("forecast", i.weather.lat, i.weather.lon, &i.weather.model, 4) });
        }
        if i.weather.configured2() {
            let place = &i.weather.place2;
            let model = weather::model_for(&i.weather.model, i.weather.lat2, i.weather.lon2);
            out.push(registry::Instance { key: "forecast2".into(), label: trh!("Weather {place}", "Wetter {place}"), every: WEATHER_TTL, config: at("forecast", i.weather.lat2, i.weather.lon2, model, 4) });
        }
        if let Some(t) = i.next_trip(today).filter(|t| t.located()) {
            let place = t.title();
            out.push(registry::Instance { key: trip_key(t), label: trh!("Weather {place}", "Wetter {place}"), every: TRIP_TTL, config: at("forecast", t.lat, t.lon, "", TRIP_DAYS) });
            // inland the answer is empty
            out.push(registry::Instance { key: sea_key(t), label: trh!("Water temperature {place}", "Wassertemperatur {place}"), every: TRIP_TTL, config: at("sea", t.lat, t.lon, "", TRIP_DAYS) });
        }
        out
    },
    fetch: |c, m| {
        let num = |k: &str| m.get(k).and_then(serde_json::Value::as_f64).unwrap_or_default();
        let text = |k: &str| m.get(k).and_then(serde_json::Value::as_str).unwrap_or_default();
        let days = num("days") as u32;
        if text("kind") == "sea" {
            Ok(serde_json::to_string(&weather::fetch_sea(c, num("lat"), num("lon"), text("tz"), days)?)?)
        } else {
            Ok(serde_json::to_string(&weather::fetch(c, num("lat"), num("lon"), text("tz"), text("model"), days)?)?)
        }
    },
    // the cache's weather source holds the snow reports too
    prune: None,
};

/// The snow reports: the household's resorts and the next holiday's, each once.
pub static SKI_FEED: registry::Feed = registry::Feed {
    source: WEATHER,
    hosts: registry::Hosts::Fixed(ski::HOSTS),
    instances: |s, today| {
        let trip = s.info.next_trip(today).map(|t| t.ski.as_slice()).unwrap_or_default();
        let mut out: Vec<registry::Instance> = vec![];
        for r in s.info.ski.iter().chain(trip).filter(|r| !r.url.trim().is_empty()) {
            let key = ski_key(&r.url);
            if out.iter().any(|i| i.key == key) {
                continue;
            }
            let name = r.short();
            let config = serde_json::json!({ "url": r.url.trim() }).as_object().cloned().unwrap_or_default();
            out.push(registry::Instance { key, label: trh!("Snow report {name}", "Schneebericht {name}"), every: WEATHER_TTL, config });
        }
        out
    },
    fetch: |c, m| {
        let url = m.get("url").and_then(serde_json::Value::as_str).unwrap_or_default();
        Ok(serde_json::to_string(&ski::fetch(c, url)?)?)
    },
    // the weather source keeps the forecasts too
    prune: None,
};

/// The calendars, waste calendars among them: each link as entered, four weeks of events.
pub static CALENDAR_FEED: registry::Feed = registry::Feed {
    source: CALENDAR,
    hosts: registry::Hosts::Links,
    instances: |s, today| {
        s.info
            .calendars
            .iter()
            .filter(|c| !c.url.trim().is_empty())
            .map(|c| {
                let name = &c.name;
                let from = today - Duration::days(1);
                let to = today + Duration::days(CAL_DAYS);
                let config = serde_json::json!({ "url": ical::address(&c.url), "name": c.name, "tz": s.schedule.timezone, "from": from, "to": to });
                registry::Instance { key: cal_key(&c.url), label: trh!("Calendar {name}", "Kalender {name}"), every: CALENDAR_TTL, config: config.as_object().cloned().unwrap_or_default() }
            })
            .collect()
    },
    fetch: |c, m| {
        let text = |k: &str| m.get(k).and_then(serde_json::Value::as_str).unwrap_or_default();
        let day = |k: &str| text(k).parse::<NaiveDate>().map_err(|e| anyhow::anyhow!("{k}: {e}"));
        let tz: Tz = text("tz").parse().unwrap_or(chrono_tz::Europe::Berlin);
        let ics = ical::fetch_with(c, text("url"))?;
        Ok(serde_json::to_string(&ical::events(&ics, text("name"), tz, day("from")?, day("to")?)?)?)
    },
    // the calendars no longer set up
    prune: Some(|db, keys| db.cache_retain(CALENDAR, keys)),
};

/// Pulls whatever is due. Cheap when nothing is: a few table lookups.
pub fn refresh(db: &Db, s: &Settings, tz: Tz, force: bool) {
    let i = &s.info;
    let today = tz.timestamp_opt(now(), 0).unwrap().date_naive();
    // the weather here, at the second place and at the next holiday (16 days, so its first
    // days come into view early), the sea there; then the holidays
    registry::refresh_feed(db, &WEATHER_FEED, s, today, force);
    registry::refresh_feed(db, &holidays::FEED, s, today, force);
    registry::refresh_feed(db, &SKI_FEED, s, today, force);
    registry::refresh_feed(db, &CALENDAR_FEED, s, today, force);
    // Untis
    let keep: Vec<String> = i.untis.kids.iter().filter(|k| k.configured()).map(kid_key).collect();
    db.cache_retain(UNTIS, &keep);
    for k in i.untis.kids.iter().filter(|k| k.configured()) {
        let key = kid_key(k);
        if untis_due(db, &key, s, tz, force) {
            let old: Option<untis::KidData> = parsed(db, UNTIS, &key);
            let r = untis::fetch(k, today - Duration::days(1), today + Duration::days(7))
                .map(|d| keep_days(d, old, today))
                .and_then(|d| Ok(serde_json::to_string(&d)?));
            note(db, UNTIS, &key, &format!("Untis {}", k.name), r);
        }
    }
    // the sources that describe themselves, last: each has a time budget, but none should
    // hold up the household's own
    registry::refresh(db, s, force);
}

/// Some schools give pupils only the next school day: a fetch later in the day may no longer
/// contain today. Days from today on that the new data lacks keep their periods from before,
/// so the afternoon still shows today's timetable.
fn keep_days(mut new: untis::KidData, old: Option<untis::KidData>, today: NaiveDate) -> untis::KidData {
    let Some(old) = old.filter(|o| o.element == new.element) else { return new };
    let have: std::collections::HashSet<NaiveDate> = new.periods.iter().map(|p| p.date).collect();
    new.periods.extend(old.periods.into_iter().filter(|p| p.date >= today && !have.contains(&p.date)));
    new.periods.sort_by(|a, b| (a.date, &a.start).cmp(&(b.date, &b.start)));
    new
}

/// Stores a fetch result and logs changes of fortune (not every repeat of the same error).
fn note(db: &Db, source: &str, key: &str, label: &str, r: Result<String>) {
    let before = db.cache_get(source, key);
    match r {
        Ok(json) => {
            db.cache_put(source, key, &json);
            if before.as_ref().is_some_and(|b| b.error.is_some()) || before.is_none() {
                db.event("info", &trh!("{label}: data fetched", "{label}: Daten geholt"), None);
            }
        }
        Err(e) => {
            let msg = e.to_string();
            if before.as_ref().and_then(|b| b.error.clone()).as_deref() != Some(msg.as_str()) {
                db.event("error", &format!("{label}: {msg}"), None);
            }
            db.cache_fail(source, key, &msg);
        }
    }
}

fn parsed<T: serde::de::DeserializeOwned>(db: &Db, source: &str, key: &str) -> Option<T> {
    db.cache_get(source, key).and_then(|r| r.json).and_then(|j| serde_json::from_str(&j).ok())
}

/// For the settings page.
pub fn status(db: &Db, s: &Settings, tz: Tz) -> Vec<SourceStatus> {
    let today = tz.timestamp_opt(now(), 0).unwrap().date_naive();
    let mut out = vec![];
    let row = |source: &'static str, key: String, label: String, summary: String| {
        let r = db.cache_get(source, &key);
        SourceStatus {
            source,
            key,
            label,
            fetched_at: r.as_ref().map(|r| r.fetched_at),
            ok_at: r.as_ref().and_then(|r| r.ok_at),
            error: r.as_ref().and_then(|r| r.error.clone()),
            summary,
        }
    };
    // shown in the web app: in the language of the request
    let l = i18n::lang();
    let today_sum = |d: &weather::Day| {
        let (lo, hi, what) = (d.tmin.round() as i32, d.tmax.round() as i32, weather::describe(d.code, l));
        tr_in!(l, "today {lo}° to {hi}°, {what}", "heute {lo}° bis {hi}°, {what}")
    };
    if s.info.weather.configured() {
        let days: Vec<weather::Day> = parsed(db, WEATHER, "forecast").unwrap_or_default();
        let sum = days.iter().find(|d| d.date == today).map(today_sum).unwrap_or_default();
        let place = &s.info.weather.place;
        out.push(row(WEATHER, "forecast".into(), tr_in!(l, "Weather · {place}", "Wetter · {place}"), sum));
    }
    if s.info.weather.configured2() {
        let days: Vec<weather::Day> = parsed(db, WEATHER, "forecast2").unwrap_or_default();
        let sum = days.iter().find(|d| d.date == today).map(today_sum).unwrap_or_default();
        let place = &s.info.weather.place2;
        out.push(row(WEATHER, "forecast2".into(), tr_in!(l, "Weather · {place}", "Wetter · {place}"), sum));
    }
    let snow_label = |name: String| tr_in!(l, "Snow report · {name}", "Schneebericht · {name}");
    for r in s.info.ski.iter().filter(|r| !r.url.trim().is_empty()) {
        let snow: Option<ski::Snow> = parsed(db, WEATHER, &ski_key(&r.url));
        out.push(row(WEATHER, ski_key(&r.url), snow_label(r.short()), snow.map(|x| x.summary(l)).unwrap_or_default()));
    }
    if let Some(t) = s.info.next_trip(today) {
        let v = trip_view_in(db, s, today, l);
        if t.located() {
            let sum = v.as_ref().map(|v| format!("{} · {}", v.when, v.weather.as_ref().map(|w| w.1.as_str()).unwrap_or(""))).unwrap_or_default();
            let title = t.title();
            out.push(row(WEATHER, trip_key(t), tr_in!(l, "Holiday · {title}", "Urlaub · {title}"), sum));
            // the water only by the sea, or when its fetch failed
            let sea: Vec<(NaiveDate, f32)> = parsed(db, WEATHER, &sea_key(t)).unwrap_or_default();
            let failed = db.cache_get(WEATHER, &sea_key(t)).is_some_and(|r| r.error.is_some());
            if !sea.is_empty() || failed {
                let sum = weather::sea_on(&sea, today).map(|w| tr_in!(l, "water today {w}°", "Wasser heute {w}°")).unwrap_or_default();
                out.push(row(WEATHER, sea_key(t), tr_in!(l, "Water temperature · {title}", "Wassertemperatur · {title}"), sum));
            }
        }
        for r in t.ski.iter().filter(|r| !r.url.trim().is_empty() && !s.info.ski.iter().any(|g| g.url == r.url)) {
            let snow: Option<ski::Snow> = parsed(db, WEATHER, &ski_key(&r.url));
            out.push(row(WEATHER, ski_key(&r.url), snow_label(r.short()), snow.map(|x| x.summary(l)).unwrap_or_default()));
        }
    }
    // holidays: the next public holiday, the next school holidays
    let region = holidays::region(&s.schedule);
    let next_public = (0..400).map(|k| today + Duration::days(k)).find_map(|d| holidays::holiday_in(db, &s.schedule, d, l).map(|n| (d, n)));
    let sum = next_public
        .map(|(d, n)| {
            let day = info::short_date_in(d, l);
            tr_in!(l, "next: {n}, {day}", "nächster: {n}, {day}")
        })
        .unwrap_or_default();
    out.push(row(holidays::SOURCE, holidays::key("public", &region, holidays::years(today)[0]), tr_in!(l, "Public holidays · {region}", "Feiertage · {region}"), sum));
    if s.info.school_holidays {
        let sum = holidays::next_school_break(db, &s.schedule, today, l)
            .map(|b| format!("{} {} – {}", b.name, info::short_date_in(b.from, l), info::short_date_in(b.to, l)))
            .unwrap_or_else(|| tr_in!(l, "none known", "keine bekannt"));
        out.push(row(holidays::SOURCE, holidays::key("school", &region, holidays::years(today)[0]), tr_in!(l, "School holidays · {region}", "Schulferien · {region}"), sum));
    }
    for c in s.info.calendars.iter().filter(|c| !c.url.trim().is_empty()) {
        let ev: Vec<ical::CalEvent> = parsed(db, CALENDAR, &cal_key(&c.url)).unwrap_or_default();
        let n = ev.iter().filter(|e| e.date >= today && e.date < today + Duration::days(7)).count();
        let name = &c.name;
        out.push(row(CALENDAR, cal_key(&c.url), tr_in!(l, "Calendar · {name}", "Kalender · {name}"), tr_in!(l, "{n} appointments in the next 7 days", "{n} Termine in den nächsten 7 Tagen")));
    }
    for k in s.info.untis.kids.iter().filter(|k| k.configured()) {
        let d: Option<untis::KidData> = parsed(db, UNTIS, &kid_key(k));
        let sum = d
            .map(|d| {
                let n = d.periods.iter().filter(|p| p.date == today).count();
                let hw = d.homework.iter().filter(|h| !h.done && h.due >= today).count();
                match d.homework_error {
                    Some(e) => tr_in!(l, "today {n} periods · homework not available ({e})", "heute {n} Stunden · Hausaufgaben nicht abrufbar ({e})"),
                    None => tr_in!(l, "today {n} periods, {hw} open homework entries", "heute {n} Stunden, {hw} offene Hausaufgaben"),
                }
            })
            .unwrap_or_default();
        out.push(row(UNTIS, kid_key(k), format!("Untis · {}", k.name), sum));
    }
    for (source, key, label, summary) in registry::status(db, s, l) {
        out.push(row(source, key, label, summary));
    }
    out
}

// -- cache → DayData --------------------------------------------------------------------

fn weather_for(db: &Db, s: &Settings, date: NaiveDate, afternoon: bool) -> Weather {
    // drawn on the picture: in the household language
    let l = i18n::household();
    let trips = trip_views(db, s, date);
    // a resort of the coming holiday shows there, not twice
    let ski: Vec<(String, String)> = ski_lines(db, s).into_iter().filter(|(n, _)| !trips.iter().any(|t| t.ski.iter().any(|(m, _)| m == n))).collect();
    let empty = |line: String| Weather { sky: info::Sky::Cloud, temp: 0, line, hours: vec![], away: None, sun: None, waste: None, ski: ski.clone(), trips: trips.clone(), battery: None };
    if !s.info.weather.configured() {
        return empty(tr_in!(l, "weather not set up", "Wetter nicht eingerichtet"));
    }
    let days: Vec<weather::Day> = parsed(db, WEATHER, "forecast").unwrap_or_default();
    match days.iter().find(|d| d.date == date) {
        Some(d) => {
            let (from, to) = if afternoon { (13, 21) } else { (7, 19) };
            // the strip: morning 8–18 h, afternoon 14–22 h, every two hours
            let hours = weather::hours(d, from + 1, 2, if afternoon { 5 } else { 6 });
            Weather { sky: weather::sky(d.code), temp: d.tmax.round() as i32, line: weather::line(d, from, to, l), hours, away: away_for(db, s, date), sun: d.sunrise.clone().zip(d.sunset.clone()), waste: None, ski, trips, battery: None }
        }
        None => empty(tr_in!(l, "no weather data", "keine Wetterdaten")),
    }
}

/// The holiday under way or next to come: countdown, the weather there, its resorts' snow.
pub fn trip_view_in(db: &Db, s: &Settings, date: NaiveDate, l: Lang) -> Option<info::TripView> {
    let t = s.info.next_trip(date)?;
    let (from, to) = t.dates()?;
    let days: Vec<weather::Day> = if t.located() { parsed(db, WEATHER, &trip_key(t)).unwrap_or_default() } else { vec![] };
    let ski = t
        .ski
        .iter()
        .filter(|r| !r.url.trim().is_empty())
        .filter_map(|r| parsed::<ski::Snow>(db, WEATHER, &ski_key(&r.url)).and_then(|x| x.line(l)).map(|line| (r.short(), line)))
        .collect();
    let mut v = trip_view_of(&t.title(), from, to, date, &days, ski, l);
    // by the sea the water goes with the weather there: "Sa 2.1.: 18 bis 24° sonnig · Wasser 22°"
    // (for the day the line is about: the first day, or today when the forecast falls short)
    let target = if from <= date { date } else { from };
    let target = if days.iter().any(|d| d.date == target) { target } else { date };
    if let Some((_, line)) = v.weather.as_mut() {
        let sea: Vec<(NaiveDate, f32)> = if t.located() { parsed(db, WEATHER, &sea_key(t)).unwrap_or_default() } else { vec![] };
        if let Some(w) = weather::sea_on(&sea, target) {
            line.push_str(&tr_in!(l, " · water {w}°", " · Wasser {w}°"));
        }
    }
    v.todo = t.due_reminders(date);
    Some(v)
}

/// What the holiday rows show (in the household language, as the picture shows it).
pub fn trip_views(db: &Db, s: &Settings, date: NaiveDate) -> Vec<info::TripView> {
    trip_views_in(db, s, date, i18n::household())
}

/// The holiday rows, by their first day: the trip under way or next to come in full; the one
/// after it, when it starts within `TRIP_DETAIL_DAYS` or has reminders due, with countdown and
/// reminders; with the countdown switched on, the next school holidays, unless a trip shown
/// falls into them.
pub fn trip_views_in(db: &Db, s: &Settings, date: NaiveDate, l: Lang) -> Vec<info::TripView> {
    let mut rows: Vec<(NaiveDate, NaiveDate, info::TripView)> = vec![];
    let first = s.info.next_trip(date);
    if let (Some(t), Some(v)) = (first, trip_view_in(db, s, date, l)) {
        let (from, to) = t.dates().unwrap_or((date, date));
        rows.push((from, to, v));
    }
    if let Some(first) = first {
        let second = s
            .info
            .trips
            .iter()
            .filter(|t| !std::ptr::eq(*t, first))
            .filter_map(|t| t.dates().map(|d| (d, t)))
            .filter(|((_, to), _)| *to >= date)
            .min_by_key(|((from, _), _)| *from);
        if let Some(((from, to), t)) = second {
            let todo = t.due_reminders(date);
            if (from - date).num_days() <= TRIP_DETAIL_DAYS || !todo.is_empty() {
                let mut v = trip_view_of(&t.title(), from, to, date, &[], vec![], l);
                v.weather = None;
                v.todo = todo;
                rows.push((from, to, v));
            }
        }
    }
    if s.info.school_holidays {
        if let Some(b) = holidays::next_school_break(db, &s.schedule, date, l) {
            if !rows.iter().any(|(f, t, _)| *f <= b.to && b.from <= *t) {
                let mut v = trip_view_of(&b.name, b.from, b.to, date, &[], vec![], l);
                v.weather = None;
                rows.push((b.from, b.to, v));
            }
        }
    }
    rows.sort_by_key(|(f, _, _)| *f);
    rows.into_iter().map(|(_, _, v)| v).collect()
}

/// From this many days before a trip its weather and snow show; before that the countdown alone.
pub const TRIP_DETAIL_DAYS: i64 = 14;

/// The tile's words for a trip from `from` to `to` (inclusive), seen on `date`.
pub fn trip_view_of(title: &str, from: NaiveDate, to: NaiveDate, date: NaiveDate, days: &[weather::Day], ski: Vec<(String, String)>, l: Lang) -> info::TripView {
    let under_way = from <= date;
    let ahead = (from - date).num_days();
    let when = if under_way {
        let n = (to - from).num_days() + 1;
        let k = (date - from).num_days() + 1;
        if n == 1 {
            tr_in!(l, "today", "heute")
        } else if k == n {
            tr_in!(l, "last day", "letzter Tag")
        } else {
            tr_in!(l, "day {k} of {n}", "Tag {k} von {n}")
        }
    } else if ahead == 1 {
        tr_in!(l, "starts tomorrow", "morgen geht's los")
    } else {
        tr_in!(l, "in {ahead} days", "noch {ahead} Tage")
    };
    // the weather on the first day once the forecast reaches it (the day itself while away),
    // until then today's weather there
    let temps = |d: &weather::Day| {
        let (lo, hi) = (d.tmin.round() as i32, d.tmax.round() as i32);
        if lo == hi { format!("{hi}°") } else { tr_in!(l, "{lo} to {hi}°", "{lo} bis {hi}°") }
    };
    let target = if under_way { date } else { from };
    let weather = match days.iter().find(|d| d.date == target) {
        Some(d) if under_way => {
            let (t, what) = (temps(d), weather::describe(d.code, l));
            Some((weather::sky(d.code), tr_in!(l, "today {t} {what}", "heute {t} {what}")))
        }
        Some(d) => {
            let (day, t, what) = (info::short_date_in(from, l), temps(d), weather::describe(d.code, l));
            Some((weather::sky(d.code), format!("{day}: {t} {what}")))
        }
        None => days.iter().find(|d| d.date == date).map(|d| {
            let (t, what) = (temps(d), weather::describe(d.code, l));
            (weather::sky(d.code), tr_in!(l, "there today {t} {what}", "heute dort {t} {what}"))
        }),
    };
    // far ahead only the countdown: weather and snow there say nothing yet, and the snow line
    // looked like a resort of its own
    if !under_way && ahead > TRIP_DETAIL_DAYS {
        return info::TripView { title: title.to_string(), when, weather: None, ski: vec![], todo: vec![] };
    }
    info::TripView { title: title.to_string(), when, weather, ski, todo: vec![] }
}

/// The second place's day in one line, when one is set and its forecast is there.
fn away_for(db: &Db, s: &Settings, date: NaiveDate) -> Option<info::Away> {
    if !s.info.weather.configured2() {
        return None;
    }
    let days: Vec<weather::Day> = parsed(db, WEATHER, "forecast2").unwrap_or_default();
    let d = days.iter().find(|d| d.date == date)?;
    // the place as picked, without the region: "Palma de Mallorca"
    let place = s.info.weather.place2.split(',').next().unwrap_or("").trim().to_string();
    Some(info::Away { place, sky: weather::sky(d.code), temp: d.tmax.round() as i32, line: weather::describe(d.code, i18n::household()) })
}

/// One line per ski resort from its latest snow report: ("Sölden", "130 cm Berg · …").
fn ski_lines(db: &Db, s: &Settings) -> Vec<(String, String)> {
    let l = i18n::household();
    s.info
        .ski
        .iter()
        .filter(|r| !r.url.trim().is_empty())
        .filter_map(|r| parsed::<ski::Snow>(db, WEATHER, &ski_key(&r.url)).and_then(|x| x.line(l)).map(|line| (r.short(), line)))
        .collect()
}

/// Finds resorts by name in bergfex's index, which is loaded once a day.
pub fn ski_search(db: &Db, q: &str) -> Result<Vec<ski::Resort>> {
    if stale(db, WEATHER, "ski-index", 24 * 3600, false) {
        let idx = ski::index();
        if idx.is_empty() {
            anyhow::bail!(tr!("bergfex cannot be reached right now.", "bergfex ist gerade nicht erreichbar."));
        }
        note(db, WEATHER, "ski-index", &trh!("Ski resorts", "Skigebiete"), Ok(serde_json::to_string(&idx)?));
    }
    let idx: Vec<ski::Resort> = parsed(db, WEATHER, "ski-index").unwrap_or_default();
    // the countries as the web app shows them
    let l = i18n::lang();
    Ok(ski::search(&idx, q).into_iter().map(|r| ski::Resort { country: ski::country_name(&r.country, l), ..r.clone() }).collect())
}

fn lesson_status(p: &untis::Period) -> Status {
    if p.code == "cancelled" {
        Status::Cancelled
    } else if p.orig_teacher.is_some() {
        Status::Substitution
    } else if p.code == "irregular" || p.orig_room.is_some() || !p.text.is_empty() {
        Status::Changed
    } else {
        Status::Normal
    }
}

/// The periods of one day, one per start time (parallel groups collapse; a cancelled one
/// gives way to a running one at the same time).
fn day_periods(d: &untis::KidData, date: NaiveDate) -> Vec<untis::Period> {
    let mut out: Vec<untis::Period> = vec![];
    for p in d.periods.iter().filter(|p| p.date == date) {
        match out.last_mut() {
            Some(last) if last.start == p.start => {
                if last.code == "cancelled" && p.code != "cancelled" {
                    *last = p.clone();
                }
            }
            _ => out.push(p.clone()),
        }
    }
    out
}

fn no_of(p: &untis::Period, i: usize) -> u32 {
    p.no.unwrap_or(i as u32 + 1)
}

/// One child's day from the cache: the periods as blocks and the one line that matters.
pub fn kid_for_day(name: &str, data: Option<&untis::KidData>, date: NaiveDate, homework_due: Option<NaiveDate>, l: Lang) -> Kid {
    let Some(d) = data else {
        return Kid { name: name.into(), lessons: vec![], note: Some((Status::Normal, tr_in!(l, "no data from Untis", "keine Daten von Untis"))), homework: vec![] };
    };
    let periods = day_periods(d, date);
    let lessons: Vec<Lesson> = periods.iter().enumerate().map(|(i, p)| Lesson { subject: p.subject.clone(), status: lesson_status(p), no: no_of(p, i) }).collect();
    let mut bits: Vec<(Status, String)> = vec![];
    let cancelled = |p: &untis::Period| p.code == "cancelled";
    let lead = periods.iter().take_while(|p| cancelled(p)).count();
    let trail = periods.iter().rev().take_while(|p| cancelled(p)).count();
    if !periods.is_empty() && lead == periods.len() {
        bits.push((Status::Cancelled, tr_in!(l, "all cancelled", "alles entfällt")));
    } else {
        if lead > 0 {
            let t = periods[lead].start.trim_start_matches('0');
            bits.push((Status::Cancelled, tr_in!(l, "starts {t}", "erst {t} los")));
        }
        if trail > 0 {
            let t = periods[periods.len() - 1 - trail].end.trim_start_matches('0');
            bits.push((Status::Cancelled, tr_in!(l, "ends {t}", "schon {t} Schluss")));
        }
        for (i, p) in periods.iter().enumerate().skip(lead).take(periods.len() - lead - trail) {
            if cancelled(p) {
                let n = no_of(p, i);
                bits.push((Status::Cancelled, tr_in!(l, "period {n} cancelled", "{n}. Std. entfällt")));
            }
        }
    }
    for (i, p) in periods.iter().enumerate() {
        if cancelled(p) {
            continue;
        }
        let n = no_of(p, i);
        if p.orig_teacher.is_some() {
            let who = &p.teacher;
            bits.push((Status::Substitution, tr_in!(l, "period {n} covered by {who}", "{n}. Std. Vertretung {who}")));
        } else if p.orig_room.is_some() {
            let room = &p.room;
            bits.push((Status::Changed, tr_in!(l, "period {n} in {room}", "{n}. Std. in {room}")));
        } else if !p.text.is_empty() {
            let text = &p.text;
            bits.push((Status::Changed, tr_in!(l, "period {n}: {text}", "{n}. Std. {text}")));
        }
    }
    let note = (!bits.is_empty()).then(|| {
        let worst = bits.iter().map(|b| b.0).max_by_key(|s| match s {
            Status::Cancelled => 3,
            Status::Substitution => 2,
            Status::Changed => 1,
            Status::Normal => 0,
        });
        (worst.unwrap_or(Status::Normal), bits.iter().take(3).map(|b| b.1.as_str()).collect::<Vec<_>>().join(" · "))
    });
    let homework = homework_due
        .map(|due| {
            d.homework
                .iter()
                .filter(|h| !h.done && h.due == due)
                .map(|h| if h.subject.is_empty() { h.text.clone() } else { format!("{} {}", h.subject, h.text) })
                .collect()
        })
        .unwrap_or_default();
    Kid { name: name.into(), lessons, note, homework }
}

/// The next date after `date` with lessons (the day the homework is due), within the data.
/// A child's day for its timetable tile on the small panels (#68).
pub struct KidDay {
    /// Its lessons, the note about them and the homework due on its next school day.
    pub kid: Kid,
    /// The day the lessons are of.
    pub date: NaiveDate,
    /// Untis has sent something for this child (otherwise the note says so).
    pub data: bool,
}

/// Every child's next day with lessons from `from` on, within a week, each looked up on its
/// own; with the homework due on its next school day after `today`, as the afternoon picture
/// lists it.
pub fn kid_days(db: &Db, s: &Settings, today: NaiveDate, from: NaiveDate, l: Lang) -> Vec<KidDay> {
    s.info
        .untis
        .kids
        .iter()
        .filter(|k| k.configured())
        .map(|k| {
            let d: Option<untis::KidData> = parsed(db, UNTIS, &kid_key(k));
            let Some(d) = d else {
                return KidDay { kid: kid_for_day(&k.name, None, from, None, l), date: from, data: false };
            };
            let date = (0..7).map(|i| from + Duration::days(i)).find(|x| !day_periods(&d, *x).is_empty()).unwrap_or(from);
            let due = next_school_day(&d, today).unwrap_or(today + Duration::days(1));
            KidDay { kid: kid_for_day(&k.name, Some(&d), date, Some(due), l), date, data: true }
        })
        .collect()
}

fn next_school_day(d: &untis::KidData, date: NaiveDate) -> Option<NaiveDate> {
    d.periods.iter().map(|p| p.date).filter(|x| *x > date && *x <= date + Duration::days(7)).min()
}

/// The day's entries of every calendar, each marked whether its calendar is a waste
/// collection schedule (those go to the weather tile, not the appointments).
fn cal_events(db: &Db, s: &Settings, date: NaiveDate) -> Vec<(bool, ical::CalEvent)> {
    cal_events_ext(db, s, date).into_iter().map(|(w, _, e)| (w, e)).collect()
}

/// As `cal_events`, also saying whether the calendar sends its multi-day entries to "Die
/// nächsten Tage" (then they leave the day lists).
fn cal_events_ext(db: &Db, s: &Settings, date: NaiveDate) -> Vec<(bool, bool, ical::CalEvent)> {
    let mut out = vec![];
    for c in s.info.calendars.iter().filter(|c| !c.url.trim().is_empty()) {
        let ev: Vec<ical::CalEvent> = parsed(db, CALENDAR, &cal_key(&c.url)).unwrap_or_default();
        let waste = waste_calendar(c, &ev);
        out.extend(ev.into_iter().filter(|e| e.date == date).map(|e| (waste, c.multiday, e)));
    }
    out
}

/// A waste collection feed (the county's pickup calendar): as the household marked it, else
/// by its name or address, or because every entry in it is a bin.
fn waste_calendar(c: &crate::settings::Calendar, ev: &[ical::CalEvent]) -> bool {
    if let Some(w) = c.waste {
        return w;
    }
    let tag = format!("{} {}", c.name, c.url).to_lowercase();
    ["abfuhr", "abfall", "müll", "muell", "wastemanagement", "entsorgung"].iter().any(|k| tag.contains(k))
        || (!ev.is_empty() && ev.iter().all(|e| waste_kind(&e.title).is_some()))
}

/// The bin behind a pickup entry: "Restabfall (privat) 2-Rad 02-woechentl." → "Restmüll".
fn waste_kind(title: &str) -> Option<&'static str> {
    let t = title.to_lowercase();
    let kinds: &[(&[&str], &str)] = &[
        (&["restabfall", "restmüll", "restmuell", "hausmüll", "hausmuell"], "Restmüll"),
        (&["bio"], "Bio"),
        (&["gelbe", "gelber"], "Gelber Sack"),
        (&["wertstoff", "verpackung"], "Wertstoff"),
        (&["papier", "pappe"], "Papier"),
        (&["karton"], "Karton"),
        (&["schadstoff"], "Schadstoffmobil"),
        (&["sperrmüll", "sperrmuell", "sperrgut"], "Sperrmüll"),
        (&["glas"], "Glas"),
        (&["grünabfall", "gruenabfall", "grünschnitt", "gruenschnitt", "gartenabfall"], "Grünabfall"),
    ];
    // OpenERZ (Switzerland) calls the general waste just "Abfall, PLZ: 8001"
    if base(title).eq_ignore_ascii_case("abfall") {
        return Some("Restmüll");
    }
    kinds.iter().find(|(words, _)| words.iter().any(|w| t.contains(w))).map(|(_, k)| *k)
}

/// The short name on the frame: the bin, or the title up to its first bracket or comma.
pub fn waste_label(title: &str) -> String {
    waste_kind(title).map(str::to_string).unwrap_or_else(|| base(title).to_string())
}

/// A pickup title without its details: "Karton, PLZ: 8001" → "Karton", "Weihnachtsbaum (privat)" → "Weihnachtsbaum".
fn base(title: &str) -> &str {
    title.split([',', '(']).next().unwrap_or(title).trim()
}

/// The next pickup of every bin from `from` on, within the calendar window, soonest first.
/// The mobile hazardous-waste collection is no bin and is left out.
pub fn waste_next(db: &Db, s: &Settings, from: NaiveDate) -> Vec<(String, NaiveDate)> {
    let mut out: Vec<(String, NaiveDate)> = vec![];
    for i in 0..CAL_DAYS {
        let date = from + Duration::days(i);
        for (_, e) in cal_events(db, s, date).into_iter().filter(|(w, _)| *w) {
            let l = waste_label(&e.title);
            if l != "Schadstoffmobil" && !out.iter().any(|(k, _)| *k == l) {
                out.push((l, date));
            }
        }
    }
    out
}

/// "Morgen: Restmüll · Wertstoff Mo 5.1.": the next date of every bin; today's (in the
/// morning) and tomorrow's by name, since the bin goes out the evening before. The first part
/// stands out when it is today's or tomorrow's.
fn waste_line(next: &[(String, NaiveDate)], today: NaiveDate, l: Lang) -> Option<info::WasteLine> {
    if next.is_empty() {
        return None;
    }
    let parts: Vec<(bool, String)> = next
        .iter()
        .map(|(bin, d)| match (*d - today).num_days() {
            0 => (true, tr_in!(l, "Today: {bin}", "Heute: {bin}")),
            1 => (true, tr_in!(l, "Tomorrow: {bin}", "Morgen: {bin}")),
            _ => {
                let day = info::short_date_in(*d, l);
                (false, format!("{bin} {day}"))
            }
        })
        .collect();
    let (soon, rest) = match parts.split_first() {
        Some(((true, first), rest)) => (first.clone(), rest),
        _ => (String::new(), &parts[..]),
    };
    Some(info::WasteLine { soon, rest: rest.iter().map(|p| p.1.as_str()).collect::<Vec<_>>().join(" · ") })
}


fn events_for(db: &Db, s: &Settings, date: NaiveDate) -> Vec<Event> {
    let mut out = vec![];
    {
        for (_, _, e) in cal_events_ext(db, s, date).into_iter().filter(|(w, m, e)| !*w && !(*m && e.day_of.1 > 1)) {
            let time = match (&e.start, e.all_day, e.day_of) {
                (Some(t), _, _) => t.trim_start_matches('0').to_string(),
                (None, true, (1, 1)) => String::new(),
                (None, _, (i, n)) if n > 1 => format!("{i}/{n}"),
                _ => String::new(),
            };
            out.push(Event { time, text: e.title });
        }
    }
    out.sort_by(|a, b| {
        let k = |t: &str| (t.is_empty() || !t.contains(':'), t.len(), t.to_string());
        k(&a.time).cmp(&k(&b.time))
    });
    out
}

fn one_day(db: &Db, s: &Settings, date: NaiveDate, afternoon: bool, with_homework: bool) -> DayData {
    let kids = s
        .info
        .untis
        .kids
        .iter()
        .filter(|k| k.configured())
        .map(|k| {
            let d: Option<untis::KidData> = parsed(db, UNTIS, &kid_key(k));
            let due = if with_homework { d.as_ref().and_then(|d| next_school_day(d, date)).or(Some(date + Duration::days(1))) } else { None };
            kid_for_day(&k.name, d.as_ref(), date, due, i18n::household())
        })
        .collect();
    DayData { date, weather: weather_for(db, s, date, afternoon), kids, events: events_for(db, s, date), afternoon, evening: false, spans: vec![], next_school: None, tomorrow: None, column: vec![], tz: chrono_tz::UTC, at: 0, stale_from: vec![] }
}

/// How far ahead "Die nächsten Tage" looks.
const SPAN_DAYS: i64 = 7;

/// Multi-day entries running now or starting within a week, from the calendars that send
/// them there (not the bins), soonest first; each once, with its whole stretch.
fn spans(db: &Db, s: &Settings, date: NaiveDate) -> Vec<info::Span> {
    let end = date + Duration::days(SPAN_DAYS);
    let mut out: Vec<info::Span> = vec![];
    for c in s.info.calendars.iter().filter(|c| c.multiday && !c.url.trim().is_empty()) {
        let ev: Vec<ical::CalEvent> = parsed(db, CALENDAR, &cal_key(&c.url)).unwrap_or_default();
        if waste_calendar(c, &ev) {
            continue;
        }
        for e in ev.iter().filter(|e| e.day_of.1 > 1) {
            let from = e.date - Duration::days(e.day_of.0 as i64 - 1);
            let to = from + Duration::days(e.day_of.1 as i64 - 1);
            if to < date || from > end || out.iter().any(|x| x.text == e.title && x.from == from && x.who == c.name) {
                continue;
            }
            out.push(info::Span { who: c.name.clone(), text: e.title.clone(), from, to });
        }
    }
    out.sort_by_key(|x| (x.from, x.to));
    out
}

/// The day as the sources know it, or None when nothing is set up (the placeholder then).
pub fn day_data(db: &Db, s: &Settings, date: NaiveDate, afternoon: bool, evening: bool) -> Option<DayData> {
    if !s.info.any_configured() {
        return None;
    }
    let mut d = one_day(db, s, date, afternoon, afternoon);
    // the next day too: the afternoon shows it, and so does a free day before a school day
    d.tomorrow = Some(Box::new(one_day(db, s, date + Duration::days(1), false, false)));
    // the afternoon's second timetable: the next day with lessons (Monday on a Friday)
    d.next_school = (1..=7)
        .map(|i| date + Duration::days(i))
        .map(|n| if n == date + Duration::days(1) { d.tomorrow.as_deref().cloned().unwrap() } else { one_day(db, s, n, false, false) })
        .find(|n| n.kids.iter().any(|k| !k.lessons.is_empty()))
        .map(Box::new);
    d.spans = spans(db, s, date);
    // the evening: today is over; tomorrow's weather (the morning strip) and appointments,
    // the timetable is the next school day's, homework stays.
    if evening {
        d = d.evening(true);
    }
    // the bins: in the afternoon today's pickup is done, so from tomorrow on
    let from = if afternoon { date + Duration::days(1) } else { date };
    d.weather.waste = waste_line(&waste_next(db, s, from), date, i18n::household());
    d.weather.battery = last_battery(db, s);
    Some(d)
}

/// The household's list for the large frame's column (#68) with what each tile from outside
/// holds now; nothing when the household keeps the column's own four.
pub fn column(db: &Db, s: &Settings) -> Vec<info::ColTile> {
    let list = &s.display.column;
    if list.is_empty() {
        return vec![];
    }
    let mut outside = crate::tiles::list(db, false);
    outside.extend(registry::tiles(db, s));
    list.iter()
        .map(|c| info::ColTile {
            key: c.key.clone(),
            keep: c.keep,
            tile: if info::ColTile::own(&c.key) { None } else { outside.iter().find(|t| t.key == c.key).cloned() },
        })
        .collect()
}

/// Part of the render key: the same data makes the same picture.
pub fn data_hash(d: &DayData) -> String {
    short_hash(&serde_json::to_string(d).unwrap_or_default())[..8].to_string()
}

/// The same for the weather alone (the overlay on a photo without the column).
pub fn weather_hash(w: &crate::info::Weather) -> String {
    short_hash(&serde_json::to_string(w).unwrap_or_default())[..8].to_string()
}

/// For the settings page: fetches a feed and says what it holds.
pub fn calendar_test(url: &str, tz: Tz) -> Result<String> {
    let ics = ical::fetch(url)?;
    let today = tz.timestamp_opt(now(), 0).unwrap().date_naive();
    let ev = ical::events(&ics, "", tz, today, today + Duration::days(14))?;
    let l = i18n::lang();
    let name = ical::calendar_name(&ics).map(|n| tr_in!(l, "Calendar “{n}”", "Kalender „{n}“")).unwrap_or_else(|| tr_in!(l, "Calendar", "Kalender"));
    let next = ev.iter().min_by_key(|e| (e.date, e.start.clone())).map(|e| {
        // "12.1." / "12 Jan": the date without the weekday
        let day = info::short_date_in(e.date, l).split_once(' ').map(|(_, d)| d.to_string()).unwrap_or_default();
        let when = match &e.start {
            Some(t) => format!("{day} {}", t.trim_start_matches('0')),
            None => day,
        };
        let title = &e.title;
        tr_in!(l, ", next: {when} {title}", ", nächster: {when} {title}")
    });
    let (n, next) = (ev.len(), next.unwrap_or_default());
    Ok(tr_in!(l, "{name}: {n} appointments in the next 14 days{next}", "{name}: {n} Termine in den nächsten 14 Tagen{next}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The weather and the holidays fetch what they fetched before, under the same cache
    /// keys, and only from their hosts.
    #[test]
    fn feeds_keep_their_keys_and_hosts() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut s = Settings::default();
        assert!((WEATHER_FEED.instances)(&s, today).is_empty());
        s.info.weather.lat = 49.0;
        s.info.weather.lon = 8.4;
        s.info.weather.model = "dwd".into();
        s.info.weather.place2 = "Sölden".into();
        s.info.weather.lat2 = 46.97;
        s.info.weather.lon2 = 11.0;
        let trip = crate::settings::Trip { name: "Ski".into(), from: "2027-02-01".into(), to: "2027-02-07".into(), place: "Sölden".into(), lat: 46.97, lon: 11.0, ..Default::default() };
        s.info.trips = vec![trip.clone()];
        let w = (WEATHER_FEED.instances)(&s, today);
        let keys: Vec<&str> = w.iter().map(|i| i.key.as_str()).collect();
        // the keys as they were before the registry: a change would lose every cached forecast
        assert_eq!(keys, ["forecast", "forecast2", "trip-1789246199", "trip-sea-1789246199"]);
        assert_eq!(w.iter().map(|i| i.every).collect::<Vec<_>>(), [WEATHER_TTL, WEATHER_TTL, TRIP_TTL, TRIP_TTL]);
        assert_eq!(w[0].config["model"], "dwd");
        assert_eq!(w[3].config["kind"], "sea");
        for i in &w {
            let (lat, lon) = (i.config["lat"].as_f64().unwrap(), i.config["lon"].as_f64().unwrap());
            let tz = i.config["tz"].as_str().unwrap();
            let m = i.config["model"].as_str().unwrap();
            let url = if i.config["kind"] == "sea" { weather::sea_url(lat, lon, tz, 16) } else { weather::url(lat, lon, tz, m, 4) };
            assert!(weather::HOSTS.contains(&host_of(&url)), "{url}");
        }
        // holidays: public ones this year and next, school ones when asked for
        let h = (holidays::FEED.instances)(&s, today);
        assert_eq!(h.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["public-DE-BY-2027", "public-DE-BY-2028"]);
        assert_eq!(
            weather::url(49.0, 8.4, "Europe/Berlin", "dwd", 4),
            "https://api.open-meteo.com/v1/dwd-icon?latitude=49.0000&longitude=8.4000&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,precipitation_sum,sunrise,sunset&hourly=weather_code,temperature_2m,precipitation_probability,is_day&forecast_days=4&timezone=Europe%2FBerlin"
        );
        // snow reports: the household's and the next holiday's, each once, under their old keys
        let resort = |url: &str| crate::settings::SkiResort { name: "Sölden - Ötztal".into(), url: url.into() };
        s.info.ski = vec![resort("https://www.bergfex.at/soelden/schneebericht/")];
        s.info.trips[0].ski = vec![resort("https://www.bergfex.at/soelden/schneebericht/"), resort("https://www.bergfex.at/obergurgl/schneebericht/"), resort(" ")];
        let k = (SKI_FEED.instances)(&s, today);
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].key, "ski-ecc81a74bc");
        assert!(k[0].label.ends_with(" Sölden") && k[0].every == WEATHER_TTL, "{}", k[0].label);
        assert!(k.iter().all(|i| ski::allowed(i.config["url"].as_str().unwrap())));
        s.info.trips.clear();
        assert_eq!((SKI_FEED.instances)(&s, today).len(), 1);
        s.info.school_holidays = true;
        assert_eq!((holidays::FEED.instances)(&s, today).len(), 4);
        // pruning drops the years no longer asked for, not the lists of places
        let dir = std::env::temp_dir().join(format!("rahmen-feeds-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        for k in ["countries", "regions-DE", "public-DE-BW-2020", &h[0].key] {
            db.cache_put(holidays::SOURCE, k, "[]");
        }
        (holidays::FEED.prune.unwrap())(&db, &[h[0].key.clone()]);
        let mut left: Vec<String> = db.cache_all(holidays::SOURCE).into_iter().map(|r| r.key).collect();
        left.sort();
        assert_eq!(left, ["countries", h[0].key.as_str(), "regions-DE"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Calendars: each link once under its old key, webcal as https, four weeks from yesterday;
    /// pruning drops the calendars no longer set up.
    #[test]
    fn calendars_keep_their_keys() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut s = Settings::default();
        let cal = |name: &str, url: &str| crate::settings::Calendar { name: name.into(), url: url.into(), ..Default::default() };
        s.info.calendars = vec![cal("Family", " webcal://calendar.example.com/ical/x/basic.ics "), cal("Bins", "https://waste.example.org/feed.ics"), cal("Empty", "  ")];
        let c = (CALENDAR_FEED.instances)(&s, today);
        // the keys as before the registry: a change would drop every cached calendar
        assert_eq!(c.iter().map(|i| i.key.as_str()).collect::<Vec<_>>(), ["6b7f8ac929", "0b8652db0b"]);
        assert_eq!(c[0].config["url"], "https://calendar.example.com/ical/x/basic.ics");
        assert_eq!((c[0].config["from"].as_str(), c[0].config["to"].as_str()), (Some("2027-01-11"), Some("2027-02-09")));
        assert_eq!(c[0].every, CALENDAR_TTL);
        assert!(matches!(CALENDAR_FEED.hosts, registry::Hosts::Links));
        let dir = std::env::temp_dir().join(format!("rahmen-cal-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        for k in ["gone", &c[0].key] {
            db.cache_put(CALENDAR, k, "[]");
        }
        (CALENDAR_FEED.prune.unwrap())(&db, &[c[0].key.clone()]);
        assert_eq!(db.cache_all(CALENDAR).into_iter().map(|r| r.key).collect::<Vec<_>>(), [c[0].key.clone()]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A feed fetches what is due, each instance once, again only when forced or its time
    /// has come; a failure waits for the retry; prune sees every instance's key first.
    #[test]
    fn a_feed_fetches_what_is_due() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        static PRUNED: AtomicUsize = AtomicUsize::new(0);
        static FEED: registry::Feed = registry::Feed {
            source: "test-feed",
            hosts: registry::Hosts::Fixed(&[]),
            instances: |_, _| {
                let one = |key: &str, ok: bool| registry::Instance { key: key.into(), label: key.into(), every: 3600, config: serde_json::json!({ "ok": ok }).as_object().cloned().unwrap() };
                vec![one("a", true), one("b", false)]
            },
            fetch: |_, m| {
                CALLS.fetch_add(1, Ordering::SeqCst);
                if m["ok"] == true { Ok("[1]".into()) } else { anyhow::bail!("down") }
            },
            prune: Some(|db, keys| {
                assert_eq!(keys, ["a", "b"]);
                // before the round's fetches: in the first round nothing is cached yet
                if PRUNED.load(Ordering::SeqCst) == 0 {
                    assert!(db.cache_get("test-feed", "a").is_none());
                }
                PRUNED.fetch_add(1, Ordering::SeqCst);
            }),
        };
        let dir = std::env::temp_dir().join(format!("rahmen-feed-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let s = Settings::default();
        let today = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        registry::refresh_feed(&db, &FEED, &s, today, false);
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
        assert_eq!(db.cache_get("test-feed", "a").and_then(|r| r.json).as_deref(), Some("[1]"));
        let b = db.cache_get("test-feed", "b").unwrap();
        assert!(b.error.is_some() && b.json.is_none());
        // fresh, and failed a moment ago: nothing
        registry::refresh_feed(&db, &FEED, &s, today, false);
        assert_eq!(CALLS.load(Ordering::SeqCst), 2);
        // forced: both again
        registry::refresh_feed(&db, &FEED, &s, today, true);
        assert_eq!(CALLS.load(Ordering::SeqCst), 4);
        assert_eq!(PRUNED.load(Ordering::SeqCst), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The real services through the Client: `cargo test --release live_feeds -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_feeds() {
        let c = registry::Client::fixed(weather::HOSTS);
        let days = weather::fetch(&c, 52.52, 13.41, "Europe/Berlin", "dwd", 4).unwrap();
        println!("weather: {} days", days.len());
        let sea = weather::fetch_sea(&c, 54.18, 7.89, "Europe/Berlin", 7).unwrap();
        println!("sea: {} days", sea.len());
        let h = holidays::fetch(&registry::Client::fixed(holidays::HOSTS), "public", "DE-BE", 2027).unwrap();
        println!("holidays: {}", h.len());
        assert!(!days.is_empty() && !h.is_empty());
        println!("places: {}", weather::geocode("Berlin").unwrap().len());
        let snow = ski::fetch(&registry::Client::fixed(ski::HOSTS), "https://www.bergfex.at/soelden/schneebericht/").unwrap();
        println!("snow: {}", snow.name);
    }

    /// Each child's timetable tile looks ahead on its own: one child's school day is not the
    /// other's, a child without data from Untis says so, and periods keep the school's numbers.
    #[test]
    fn each_child_looks_ahead_on_its_own() {
        let dir = std::env::temp_dir().join(format!("rahmen-kids-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let today = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap(); // a Friday
        let kid = |name: &str| crate::settings::UntisKid { name: name.into(), server: "school.example".into(), user: name.to_lowercase(), ..Default::default() };
        let mut s = Settings::default();
        s.info.untis.kids = vec![kid("Mia"), kid("Ben"), kid("Lea")];
        // Mia: Monday from the 2nd period, homework due then; Ben: nothing this week; Lea: no data yet
        let mia = untis::KidData {
            periods: vec![p("2027-01-18", "08:50", "09:35", 2, "M", ""), p("2027-01-18", "09:50", "10:35", 3, "D", "")],
            homework: vec![untis::Homework { date: today, due: NaiveDate::from_ymd_opt(2027, 1, 18).unwrap(), subject: "M".into(), text: "p. 42".into(), done: false }],
            ..Default::default()
        };
        db.cache_put(UNTIS, &kid_key(&s.info.untis.kids[0]), &serde_json::to_string(&mia).unwrap());
        db.cache_put(UNTIS, &kid_key(&s.info.untis.kids[1]), &serde_json::to_string(&untis::KidData::default()).unwrap());
        let days = kid_days(&db, &s, today, today, Lang::En);
        assert_eq!(days[0].date, NaiveDate::from_ymd_opt(2027, 1, 18).unwrap());
        assert_eq!(days[0].kid.lessons.iter().map(|l| l.no).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(days[0].kid.homework, ["M p. 42"]);
        assert!(days[1].data && days[1].kid.lessons.is_empty() && days[1].date == today);
        assert!(!days[2].data && days[2].kid.note.is_some() && days[2].date == today);
        let _ = std::fs::remove_dir_all(dir);
    }


    #[test]
    fn later_fetch_keeps_today() {
        let day = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
        let morning = untis::KidData { periods: vec![p("2026-12-21", "08:00", "08:45", 1, "D", ""), p("2026-12-21", "08:50", "09:35", 2, "M", "")], ..Default::default() };
        // at noon the school gives only the next school day
        let noon = untis::KidData { periods: vec![p("2026-12-22", "08:00", "08:45", 1, "E", "")], ..Default::default() };
        let merged = keep_days(noon.clone(), Some(morning.clone()), day("2026-12-21"));
        assert_eq!(merged.periods.len(), 3);
        assert_eq!(merged.periods[0].subject, "D");
        // yesterday's are not carried along
        assert_eq!(keep_days(noon.clone(), Some(morning.clone()), day("2026-12-22")).periods.len(), 1);
        // a day the new data has wins (changes come through)
        let changed = untis::KidData { periods: vec![p("2026-12-21", "08:00", "08:45", 1, "D", "cancelled")], ..Default::default() };
        assert_eq!(keep_days(changed, Some(morning), day("2026-12-21")).periods.len(), 1);
    }

    #[test]
    fn span_when() {
        let day = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d").unwrap();
        let s = |f: &str, t: &str| info::Span { who: "Alex".into(), text: "Dienstreise".into(), from: day(f), to: day(t) };
        let today = day("2026-12-21");
        assert_eq!(s("2026-12-20", "2026-12-23").when_in(today, Lang::De), "bis Mi 23.12.");
        assert_eq!(s("2026-12-20", "2026-12-23").when_in(today, Lang::En), "until Wed 23 Dec");
        assert_eq!(s("2026-12-20", "2026-12-22").when_in(today, Lang::De), "bis morgen");
        assert_eq!(s("2026-12-19", "2026-12-21").when_in(today, Lang::De), "bis heute");
        assert_eq!(s("2026-12-19", "2026-12-21").when_in(today, Lang::En), "until today");
        assert_eq!(s("2026-12-24", "2026-12-26").when_in(today, Lang::De), "Do 24.–Sa 26.12.");
        assert_eq!(s("2026-12-24", "2026-12-26").when_in(today, Lang::En), "Thu 24–Sat 26 Dec");
        assert_eq!(s("2026-12-30", "2027-01-02").when_in(today, Lang::De), "Mi 30.12.–Sa 2.1.");
        assert_eq!(s("2026-12-30", "2027-01-02").when_in(today, Lang::En), "Wed 30 Dec–Sat 2 Jan");
    }
    fn p(date: &str, start: &str, end: &str, no: u32, su: &str, code: &str) -> untis::Period {
        untis::Period {
            date: NaiveDate::parse_from_str(date, "%Y-%m-%d").unwrap(),
            start: start.into(),
            end: end.into(),
            no: Some(no),
            subject: su.into(),
            code: code.into(),
            ..Default::default()
        }
    }

    #[test]
    fn note_says_when_to_leave() {
        let d = untis::KidData {
            periods: vec![
                p("2026-12-21", "08:00", "08:45", 1, "D", "cancelled"),
                p("2026-12-21", "08:50", "09:35", 2, "M", "cancelled"),
                p("2026-12-21", "09:55", "10:40", 3, "E", ""),
                p("2026-12-21", "10:45", "11:30", 4, "Sp", ""),
                p("2026-12-21", "11:50", "12:35", 5, "Ku", "cancelled"),
                p("2026-12-22", "08:00", "08:45", 1, "D", ""),
            ],
            homework: vec![untis::Homework {
                date: NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(),
                due: NaiveDate::from_ymd_opt(2026, 12, 22).unwrap(),
                subject: "M".into(),
                text: "S. 42".into(),
                done: false,
            }],
            ..Default::default()
        };
        let date = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let k = kid_for_day("Mia", Some(&d), date, next_school_day(&d, date), Lang::De);
        assert_eq!(k.lessons.len(), 5);
        assert_eq!(k.lessons[0].status, Status::Cancelled);
        assert_eq!(k.note.as_ref().unwrap().1, "erst 9:55 los · schon 11:30 Schluss");
        let en = kid_for_day("Mia", Some(&d), date, None, Lang::En);
        assert_eq!(en.note.unwrap().1, "starts 9:55 · ends 11:30");
        assert_eq!(k.homework, vec!["M S. 42".to_string()]);
    }
}

#[cfg(test)]
mod waste_tests {
    use super::*;

    #[test]
    fn pickup_titles_get_short_names() {
        assert_eq!(waste_label("Restabfall (privat) 2-Rad 02-woechentl."), "Restmüll");
        assert_eq!(waste_label("Wertstoff (privat) 2-Rad 02-woechentl."), "Wertstoff");
        assert_eq!(waste_label("Mobile Schadstoffsammlung "), "Schadstoffmobil");
        assert_eq!(waste_label("Biotonne"), "Bio");
        assert_eq!(waste_label("Altpapier (4-wöchentl.)"), "Papier");
        assert_eq!(waste_label("Weihnachtsbaum-Abholung"), "Weihnachtsbaum-Abholung");
        // OpenERZ (Switzerland), in German
        assert_eq!(waste_label("Abfall, PLZ: 8001"), "Restmüll");
        assert_eq!(waste_label("Bioabfall, Gebiet: Adlerweg"), "Bio");
        assert_eq!(waste_label("Karton, PLZ: 8001"), "Karton");
        assert_eq!(waste_label("Sperrgut, Gebiet: süd"), "Sperrmüll");
    }

    #[test]
    fn waste_calendar_by_name_address_or_content() {
        let c = |name: &str, url: &str| crate::settings::Calendar { name: name.into(), url: url.into(), multiday: true, waste: None, key: String::new() };
        let ev = |title: &str| ical::CalEvent {
            date: NaiveDate::from_ymd_opt(2026, 12, 29).unwrap(),
            start: None,
            end: None,
            all_day: true,
            day_of: (1, 1),
            title: title.into(),
            calendar: String::new(),
        };
        assert!(waste_calendar(&c("Abfuhrtermine", "https://x/feed.ics"), &[]));
        assert!(waste_calendar(&c("", "https://waste.awb-landkreis-karlsruhe.de/WasteManagementKarlsruheHaushalteBlank/x"), &[]));
        assert!(waste_calendar(&c("Stadt", "https://x/a.ics"), &[ev("Restabfall"), ev("Bio")]));
        assert!(!waste_calendar(&c("Familie", "https://x/a.ics"), &[ev("Zahnarzt"), ev("Biotonne rausstellen")]));
        assert!(!waste_calendar(&c("Familie", "https://x/a.ics"), &[]));
        // what the household marked wins over the guess
        let marked = |name: &str, w: bool| crate::settings::Calendar { waste: Some(w), ..c(name, "https://x/a.ics") };
        assert!(waste_calendar(&marked("Gemeinde", true), &[ev("Karton")]));
        assert!(!waste_calendar(&marked("Abfuhr-AG Elternbeirat", false), &[ev("Bio")]));
    }

    #[test]
    fn bins_line_names_today_and_tomorrow_and_dates_the_rest() {
        let d = |m: u32, day: u32| NaiveDate::from_ymd_opt(if m == 1 { 2027 } else { 2026 }, m, day).unwrap();
        let today = d(12, 28);
        let next = vec![("Restmüll".to_string(), d(12, 29)), ("Wertstoff".to_string(), d(1, 5))];
        let text = |l: Option<info::WasteLine>| l.map(|w| (w.soon.clone(), w.text()));
        assert_eq!(text(waste_line(&next, today, Lang::De)), Some(("Morgen: Restmüll".into(), "Morgen: Restmüll · Wertstoff Di 5.1.".into())));
        assert_eq!(text(waste_line(&next, today, Lang::En)), Some(("Tomorrow: Restmüll".into(), "Tomorrow: Restmüll · Wertstoff Tue 5 Jan".into())));
        assert_eq!(text(waste_line(&next, d(12, 29), Lang::De)), Some(("Heute: Restmüll".into(), "Heute: Restmüll · Wertstoff Di 5.1.".into())));
        // no pickup today or tomorrow: nothing stands out
        assert_eq!(text(waste_line(&next[1..], today, Lang::De)), Some((String::new(), "Wertstoff Di 5.1.".into())));
        assert_eq!(waste_line(&[], today, Lang::De), None);
    }
}

#[cfg(test)]
mod trip_tests {
    use super::*;
    use crate::settings::{Info, Trip};

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }
    fn day(date: &str, code: i32, lo: f32, hi: f32) -> weather::Day {
        weather::Day { date: d(date), code, tmax: hi, tmin: lo, precip_prob: 0, precip_sum: 0.0, hours: vec![], sunrise: None, sunset: None }
    }
    fn trip(name: &str, from: &str, to: &str) -> Trip {
        Trip { name: name.into(), from: from.into(), to: to.into(), ..Default::default() }
    }

    #[test]
    fn holiday_rows_a_second_trip_and_the_school_holidays() {
        let dir = std::env::temp_dir().join(format!("rahmen-trips-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let mut s = Settings::default();
        s.schedule.state = "DE-BW".into();
        let school = |from: &str, to: &str, n: &str| holidays::Entry { from: d(from), to: d(to), de: n.into(), en: String::new(), local: n.into() };
        let y27 = vec![school("2026-12-23", "2027-01-09", "Weihnachtsferien"), school("2027-03-25", "2027-03-25", "Gründonnerstag"), school("2027-03-30", "2027-04-03", "Osterferien")];
        db.cache_put(holidays::SOURCE, &holidays::key("school", "DE-BW", 2027), &serde_json::to_string(&y27).unwrap());
        let mut ski = trip("Ski", "2027-01-02", "2027-01-09");
        ski.reminders = vec![crate::settings::Reminder { text: "Skipässe".into(), days: 30, done: false }];
        s.info.trips = vec![trip("Oma", "2026-12-24", "2026-12-26"), ski, trip("Sommer", "2027-08-01", "2027-08-14")];
        let titles = |date: &str, s: &Settings| trip_views_in(&db, s, d(date), Lang::De).into_iter().map(|v| format!("{} {}", v.title, v.when)).collect::<Vec<_>>();
        // the second trip comes along: soon, with a reminder due; the third does not
        assert_eq!(titles("2026-12-22", &s), ["Oma noch 2 Tage", "Ski noch 11 Tage"]);
        // the school holidays only when switched on, and not while a trip falls into them
        s.info.school_holidays = true;
        assert_eq!(titles("2026-12-22", &s), ["Oma noch 2 Tage", "Ski noch 11 Tage"]);
        // after the trips: Gründonnerstag and the Easter holidays as one, named after the longer
        assert_eq!(titles("2027-03-01", &s), ["Osterferien noch 24 Tage", "Sommer noch 153 Tage"]);
        s.info.trips.clear();
        assert_eq!(titles("2026-12-28", &s), ["Weihnachtsferien Tag 6 von 18"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_next_trip_is_the_one_under_way_or_the_earliest_to_come() {
        let i = Info { trips: vec![trip("Ostern", "2027-03-27", "2027-04-03"), trip("Ski", "2027-01-02", "2027-01-09"), trip("Herbst", "2026-10-30", "2026-11-06")], ..Default::default() };
        assert_eq!(i.next_trip(d("2026-12-20")).unwrap().name, "Ski");
        assert_eq!(i.next_trip(d("2027-01-09")).unwrap().name, "Ski");
        assert_eq!(i.next_trip(d("2027-01-10")).unwrap().name, "Ostern");
        assert!(i.next_trip(d("2027-04-04")).is_none());
    }

    #[test]
    fn countdown_and_weather_line() {
        let (from, to) = (d("2027-01-02"), d("2027-01-09"));
        // far ahead: today's weather there
        let days = vec![day("2026-12-20", 71, -8.4, -2.0)];
        let v = trip_view_of("Sölden", from, to, d("2026-12-20"), &days, vec![], Lang::De);
        assert_eq!(v.when, "noch 13 Tage");
        assert_eq!(v.weather.unwrap().1, "heute dort -8 bis -2° Schnee");
        let v = trip_view_of("Sölden", from, to, d("2026-12-20"), &days, vec![], Lang::En);
        assert_eq!((v.when.as_str(), v.weather.unwrap().1.as_str()), ("in 13 days", "there today -8 to -2° snow"));
        // the forecast reaches the first day
        let days = vec![day("2027-01-01", 3, 1.0, 1.0), day("2027-01-02", 0, -5.0, 1.0)];
        let v = trip_view_of("Sölden", from, to, d("2027-01-01"), &days, vec![], Lang::De);
        assert_eq!(v.when, "morgen geht's los");
        assert_eq!(v.weather.unwrap().1, "Sa 2.1.: -5 bis 1° sonnig");
        let v = trip_view_of("Sölden", from, to, d("2027-01-01"), &days, vec![], Lang::En);
        assert_eq!((v.when.as_str(), v.weather.unwrap().1.as_str()), ("starts tomorrow", "Sat 2 Jan: -5 to 1° sunny"));
        // under way
        let v = trip_view_of("Sölden", from, to, d("2027-01-04"), &[], vec![], Lang::De);
        assert_eq!((v.when.as_str(), v.weather.is_none()), ("Tag 3 von 8", true));
        assert_eq!(trip_view_of("x", from, to, to, &[], vec![], Lang::De).when, "letzter Tag");
        // seven weeks ahead: the countdown alone, no weather, no snow
        let v = trip_view_of("Ski", d("2027-02-06"), d("2027-02-13"), d("2026-12-21"), &[day("2026-12-21", 71, -3.0, 0.0)], vec![("Bellecombe".into(), "120 cm Berg".into())], Lang::De);
        assert_eq!((v.when.as_str(), v.weather.is_none(), v.ski.is_empty()), ("noch 47 Tage", true, true));
    }

    #[test]
    fn reminders_show_from_their_day_until_the_first_day() {
        use crate::settings::Reminder;
        let r = |text: &str, days: i64, done: bool| Reminder { text: text.into(), days, done };
        let mut t = trip("Ski", "2027-01-09", "2027-01-16");
        t.reminders = vec![r("Skipässe kaufen", 7, false), r("Vignette", 30, false), r("Winterreifen", 30, true), r("  ", 3, false), r("Packen", 0, false)];
        assert_eq!(t.due_reminders(d("2026-12-09")), Vec::<String>::new());
        assert_eq!(t.due_reminders(d("2026-12-10")), vec!["Vignette"]);
        assert_eq!(t.due_reminders(d("2027-01-02")), vec!["Skipässe kaufen", "Vignette"]);
        assert_eq!(t.due_reminders(d("2027-01-09")), vec!["Skipässe kaufen", "Vignette", "Packen"]);
        assert!(t.due_reminders(d("2027-01-10")).is_empty());
        // absurd numbers do not overflow: a year at most
        t.reminders = vec![r("x", i64::MAX, false), r("y", -5, false)];
        assert_eq!(t.due_reminders(d("2026-01-09")), vec!["x"]);
        assert!(t.due_reminders(d("2026-01-08")).is_empty());
        assert_eq!(t.due_reminders(d("2027-01-09")), vec!["x", "y"]);
        // stored before reminders existed
        let old: Trip = serde_json::from_str(r#"{"name":"x","from":"2027-01-02","to":"2027-01-09"}"#).unwrap();
        assert!(old.reminders.is_empty());
    }
}

#[cfg(test)]
mod migrate_tests {
    use crate::settings::{Settings, Vacation};

    #[test]
    fn old_vacations_become_holidays_on_the_weekend_plan() {
        let mut s = Settings::default();
        s.schedule.vacations.push(Vacation { from: "2027-02-15".into(), to: "2027-02-19".into(), name: "Fasching".into() });
        s.migrate();
        assert!(s.schedule.vacations.is_empty());
        assert_eq!(s.info.trips.len(), 1);
        assert!(s.info.trips[0].weekend);
        assert_eq!(s.info.trips[0].title(), "Fasching");
        // a holiday stored before the switch existed runs as weekend
        let t: crate::settings::Trip = serde_json::from_str(r#"{"name":"x","from":"2027-01-02","to":"2027-01-09"}"#).unwrap();
        assert!(t.weekend);
    }
}

/// Rough battery use per day at this schedule: each wake costs ~1.15 %, plus ~0.5 %/day asleep
/// (measured by tesserae.em32dx).
pub fn battery_pct_per_day(s: &Settings) -> f64 {
    let per_week = s.schedule.weekday.len() * 5 + s.schedule.weekend.len() * 2;
    per_week as f64 / 7.0 * 1.15 + 0.5
}

/// The battery the frame reported last: the icon in steps of 5 % (so a small change makes no new
/// picture) and the days left, counting down to the 10 % the frame keeps for itself.
pub fn last_battery(db: &Db, s: &Settings) -> Option<info::Battery> {
    let (pct, charging): (f64, Option<i64>) = db
        .conn()
        .query_row(
            &format!(
                "SELECT battery_pct, charging FROM telemetry WHERE battery_pct IS NOT NULL \
                 AND device_id NOT IN (SELECT device_id FROM devices WHERE kind IN ({})) ORDER BY at DESC LIMIT 1",
                crate::panels::kinds_sql()
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()?;
    let days = ((pct - 10.0).max(0.0) / battery_pct_per_day(s)).floor() as u32;
    Some(info::Battery { pct: ((pct / 5.0).round() * 5.0).clamp(0.0, 100.0) as u8, days, charging: charging.unwrap_or(0) != 0 })
}
