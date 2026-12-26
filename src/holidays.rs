//! Public and school holidays. Public holidays put days on the weekend plan; school holidays
//! give the holiday tile a countdown.
//!
//! The data comes from OpenHolidays (openholidaysapi.org: no key, about 35 countries, their
//! regions and towns), cached per kind, region and year. Without it (no network yet, a year
//! the API does not cover) Germany falls back to the table computed here.

use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

use crate::db::{now, Db};
use crate::i18n::Lang;
use crate::settings::Schedule;

/// The cache's source name.
pub const SOURCE: &str = "holidays";
/// Holiday data changes rarely: once a week is plenty.
pub const TTL: i64 = 7 * 86400;
/// The list of countries and regions for the settings page.
const PLACES_TTL: i64 = 30 * 86400;
const API: &str = "https://openholidaysapi.org";

/// A public holiday or a stretch of school holidays, `to` inclusive.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The name in German and English, where the API has them, else in the country's language.
    #[serde(default)]
    pub de: String,
    #[serde(default)]
    pub en: String,
    #[serde(default)]
    pub local: String,
}

impl Entry {
    pub fn name(&self, l: Lang) -> String {
        let (de, en) = (self.de.as_str(), self.en.as_str());
        let s = match l {
            Lang::De if !de.is_empty() => de.to_string(),
            Lang::De => self.local.clone(),
            Lang::En if !en.is_empty() => en.to_string(),
            Lang::En if !de.is_empty() => english(de).to_string(),
            Lang::En => self.local.clone(),
        };
        if s.is_empty() { [de, en, &self.local].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string() } else { s }
    }
}

/// "public" or "school", the region (e.g. "DE-BY"), the year.
pub fn key(kind: &str, region: &str, year: i32) -> String {
    format!("{kind}-{region}-{year}")
}

/// The region the settings ask for: "DE-BY". Old settings had the German state alone ("BY").
pub fn region(sc: &Schedule) -> String {
    let st = sc.state.trim();
    if st.is_empty() {
        sc.country.trim().to_uppercase()
    } else if st.contains('-') {
        st.to_string()
    } else {
        format!("{}-{st}", sc.country.trim().to_uppercase())
    }
}

/// The country part of a region: "DE-BY" → "DE".
fn country_of(region: &str) -> &str {
    region.split('-').next().unwrap_or("")
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// One year of public ("public") or school ("school") holidays that apply in `region`.
pub fn fetch(c: &crate::sources::registry::Client, kind: &str, region: &str, year: i32) -> Result<Vec<Entry>> {
    let path = if kind == "school" { "SchoolHolidays" } else { "PublicHolidays" };
    let country = country_of(region);
    let sub = if region.contains('-') { format!("&subdivisionCode={}", enc(region)) } else { String::new() };
    let url = format!("{API}/{path}?countryIsoCode={}{sub}&validFrom={year}-01-01&validTo={year}-12-31", enc(country));
    parse(&c.read(&url)?, region)
}

/// OpenHolidays' host.
pub const HOSTS: &[&str] = &["openholidaysapi.org"];

/// Public holidays (the weekend plan) and, when asked for, school holidays (the countdown) of
/// the schedule's region: this year and next.
pub static FEED: crate::sources::registry::Feed = crate::sources::registry::Feed {
    source: SOURCE,
    hosts: crate::sources::registry::Hosts::Fixed(HOSTS),
    instances: |s, today| {
        let region = region(&s.schedule);
        let mut out = vec![];
        for y in years(today) {
            for kind in ["public", "school"] {
                if kind == "school" && !s.info.school_holidays {
                    continue;
                }
                let label = if kind == "school" { trh!("School holidays {y}", "Schulferien {y}") } else { trh!("Public holidays {y}", "Feiertage {y}") };
                let config = serde_json::json!({ "kind": kind, "region": region, "year": y }).as_object().cloned().unwrap_or_default();
                out.push(crate::sources::registry::Instance { key: key(kind, &region, y), label, every: TTL, config });
            }
        }
        out
    },
    fetch: |c, m| {
        let text = |k: &str| m.get(k).and_then(serde_json::Value::as_str).unwrap_or_default();
        let year = m.get("year").and_then(serde_json::Value::as_i64).unwrap_or_default() as i32;
        Ok(serde_json::to_string(&fetch(c, text("kind"), text("region"), year)?)?)
    },
    // the years and regions no longer asked for; the countries and regions lists stay
    prune: Some(|db, keys| {
        let mut keep: Vec<String> = db.cache_all(SOURCE).into_iter().map(|r| r.key).filter(|k| !k.starts_with("public-") && !k.starts_with("school-")).collect();
        keep.extend(keys.iter().cloned());
        db.cache_retain(SOURCE, &keep);
    }),
};

#[derive(Deserialize)]
struct Text {
    language: String,
    text: String,
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

/// The API's answer, the entries for `region` kept: nationwide ones, those of the region, and
/// those of a region it lies in ("DE-BY" counts in "DE-BY-AU"), not those of a town in it.
pub fn parse(json: &str, region: &str) -> Result<Vec<Entry>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct H {
        start_date: NaiveDate,
        end_date: NaiveDate,
        #[serde(default)]
        name: Vec<Text>,
        #[serde(default)]
        nationwide: bool,
        #[serde(default)]
        subdivisions: Vec<Code>,
    }
    let hs: Vec<H> = serde_json::from_str(json)?;
    let mut out: Vec<Entry> = vec![];
    for h in hs {
        let applies = h.nationwide || h.subdivisions.iter().any(|s| region == s.code || region.starts_with(&format!("{}-", s.code)));
        if !applies {
            continue;
        }
        let get = |l: &str| h.name.iter().find(|n| n.language.eq_ignore_ascii_case(l)).map(|n| n.text.trim().to_string()).unwrap_or_default();
        let e = Entry { from: h.start_date, to: h.end_date.max(h.start_date), de: get("DE"), en: get("EN"), local: h.name.first().map(|n| n.text.trim().to_string()).unwrap_or_default() };
        // Swiss school holidays come once per school level: the same dates and name
        if !out.iter().any(|o| o.from == e.from && o.to == e.to && o.local == e.local) {
            out.push(e);
        }
    }
    out.sort_by_key(|e| (e.from, e.to));
    Ok(out)
}

/// The cached entries of one kind for the year, if fetched.
fn cached(db: &Db, kind: &str, region: &str, year: i32) -> Option<Vec<Entry>> {
    db.cache_get(SOURCE, &key(kind, region, year)).and_then(|r| r.json).and_then(|j| serde_json::from_str(&j).ok())
}

/// The holiday's name, if `date` is a public holiday under these settings, in the language of
/// the request (or the household's).
pub fn holiday(db: &Db, sc: &Schedule, date: NaiveDate) -> Option<String> {
    holiday_in(db, sc, date, crate::i18n::lang())
}

/// As `holiday`, in the given language.
pub fn holiday_in(db: &Db, sc: &Schedule, date: NaiveDate, l: Lang) -> Option<String> {
    let region = region(sc);
    match cached(db, "public", &region, date.year()) {
        Some(v) if !v.is_empty() => v.iter().find(|e| e.from <= date && date <= e.to).map(|e| e.name(l)),
        // nothing fetched, or a year the API has nothing for: Germany has the table
        _ if country_of(&region) == "DE" => builtin(date, region.strip_prefix("DE-").unwrap_or("")).map(|de| match l {
            Lang::De => de.to_string(),
            Lang::En => english(de).to_string(),
        }),
        _ => None,
    }
}

/// A stretch of school holidays: pieces only a weekend or public holiday apart count as one
/// ("Gründonnerstag" and the Easter holidays after it). Named after its longest piece.
#[derive(Clone, Debug, PartialEq)]
pub struct Break {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub name: String,
}

/// The school holidays under way on `date`, else the next ones (from this year's and next
/// year's data, as far as fetched).
pub fn next_school_break(db: &Db, sc: &Schedule, date: NaiveDate, l: Lang) -> Option<Break> {
    let region = region(sc);
    let mut pieces: Vec<Entry> = (date.year() - 1..=date.year() + 1).filter_map(|y| cached(db, "school", &region, y)).flatten().collect();
    pieces.sort_by_key(|e| (e.from, e.to));
    pieces.dedup_by(|a, b| a.from == b.from && a.to == b.to);
    let off = |d: NaiveDate| matches!(d.weekday(), Weekday::Sat | Weekday::Sun) || holiday_in(db, sc, d, l).is_some();
    merge(&pieces, off, l).into_iter().find(|b| b.to >= date)
}

/// Joins pieces whose gap consists of days off only. `pieces` sorted by start.
pub fn merge(pieces: &[Entry], off: impl Fn(NaiveDate) -> bool, l: Lang) -> Vec<Break> {
    let mut out: Vec<(Break, i64)> = vec![];
    for p in pieces {
        let len = (p.to - p.from).num_days() + 1;
        if let Some((b, longest)) = out.last_mut() {
            let mut d = b.to + Duration::days(1);
            while d < p.from && off(d) {
                d += Duration::days(1);
            }
            if d >= p.from {
                b.to = b.to.max(p.to);
                if len > *longest {
                    *longest = len;
                    b.name = p.name(l);
                }
                continue;
            }
        }
        out.push((Break { from: p.from, to: p.to, name: p.name(l) }, len));
    }
    out.into_iter().map(|(b, _)| b).collect()
}

/// The years worth fetching on `date`: this one and the next (a countdown in December).
pub fn years(date: NaiveDate) -> [i32; 2] {
    [date.year(), date.year() + 1]
}

// -- countries and regions for the settings page ----------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Place {
    pub id: String,
    pub label: String,
}

/// The countries the API knows, names in `l`.
pub fn countries(db: &Db, l: Lang) -> Result<Vec<Place>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct C {
        iso_code: String,
        #[serde(default)]
        name: Vec<Text>,
    }
    let json = places_json(db, "countries", &format!("{API}/Countries"))?;
    let cs: Vec<C> = serde_json::from_str(&json)?;
    let mut out: Vec<Place> = cs.into_iter().map(|c| Place { label: pick(&c.name, l).unwrap_or_else(|| c.iso_code.clone()), id: c.iso_code }).collect();
    out.sort_by(|a, b| a.label.cmp(&b.label));
    Ok(out)
}

/// A country's regions, the towns and districts in them indented under them
/// ("Bayern", "Bayern › Augsburg").
pub fn regions(db: &Db, country: &str, l: Lang) -> Result<Vec<Place>> {
    #[derive(Deserialize)]
    struct S {
        code: String,
        #[serde(default)]
        name: Vec<Text>,
        #[serde(default)]
        children: Vec<S>,
    }
    fn walk(s: &[S], prefix: &str, l: Lang, out: &mut Vec<Place>) {
        for x in s {
            let name = pick(&x.name, l).unwrap_or_else(|| x.code.clone());
            let label = if prefix.is_empty() { name } else { format!("{prefix} › {name}") };
            out.push(Place { id: x.code.clone(), label: label.clone() });
            walk(&x.children, &label, l, out);
        }
    }
    let c = country.trim().to_uppercase();
    if c.len() != 2 || !c.bytes().all(|b| b.is_ascii_uppercase()) {
        anyhow::bail!(tr!("unknown country", "unbekanntes Land"));
    }
    let json = places_json(db, &format!("regions-{c}"), &format!("{API}/Subdivisions?countryIsoCode={c}"))?;
    let mut top: Vec<S> = serde_json::from_str(&json)?;
    top.sort_by_key(|s| pick(&s.name, l).unwrap_or_default());
    let mut out = vec![];
    walk(&top, "", l, &mut out);
    Ok(out)
}

fn pick(names: &[Text], l: Lang) -> Option<String> {
    let want = match l {
        Lang::De => "DE",
        Lang::En => "EN",
    };
    names.iter().find(|n| n.language.eq_ignore_ascii_case(want)).or_else(|| names.first()).map(|n| n.text.clone())
}

/// The API's lists, kept a month.
fn places_json(db: &Db, key: &str, url: &str) -> Result<String> {
    if let Some(r) = db.cache_get(SOURCE, key) {
        if let (Some(ok), Some(j)) = (r.ok_at, r.json.clone()) {
            if ok + PLACES_TTL > now() {
                return Ok(j);
            }
        }
    }
    match crate::sources::registry::Client::fixed(HOSTS).read(url) {
        Ok(j) => {
            db.cache_put(SOURCE, key, &j);
            Ok(j)
        }
        // an old list beats none
        Err(e) => db.cache_get(SOURCE, key).and_then(|r| r.json).ok_or(e),
    }
}

// -- the German table, for when the API cannot be reached -------------------------------

fn easter(year: i32) -> NaiveDate {
    // Anonymous Gregorian algorithm (Meeus/Jones/Butcher)
    let a = year % 19;
    let b = year / 100;
    let c = year % 100;
    let d = b / 4;
    let e = b % 4;
    let f = (b + 8) / 25;
    let g = (b - f + 1) / 3;
    let h = (19 * a + b - d - g + 15) % 30;
    let i = c / 4;
    let k = c % 4;
    let l = (32 + 2 * e + 2 * i - h - k) % 7;
    let m = (a + 11 * h + 22 * l) / 451;
    let month = (h + l - 7 * m + 114) / 31;
    let day = ((h + l - 7 * m + 114) % 31) + 1;
    NaiveDate::from_ymd_opt(year, month as u32, day as u32).unwrap()
}

/// The English name of a German holiday, school holidays included.
fn english(de: &str) -> &str {
    match de {
        "Neujahr" => "New Year's Day",
        "Heilige Drei Könige" => "Epiphany",
        "Frauentag" | "Internationaler Frauentag" => "Women's Day",
        "Tag der Arbeit" => "Labour Day",
        "Mariä Himmelfahrt" => "Assumption Day",
        "Weltkindertag" => "Children's Day",
        "Tag der Deutschen Einheit" => "German Unity Day",
        "Reformationstag" => "Reformation Day",
        "Allerheiligen" => "All Saints' Day",
        "1. Weihnachtstag" | "Erster Weihnachtstag" => "Christmas Day",
        "2. Weihnachtstag" | "Zweiter Weihnachtstag" => "Boxing Day",
        "Karfreitag" => "Good Friday",
        "Ostersonntag" => "Easter Sunday",
        "Ostermontag" => "Easter Monday",
        "Christi Himmelfahrt" => "Ascension Day",
        "Pfingstsonntag" => "Whit Sunday",
        "Pfingstmontag" => "Whit Monday",
        "Fronleichnam" => "Corpus Christi",
        "Buß- und Bettag" => "Day of Repentance and Prayer",
        "Weihnachtsferien" => "Christmas holidays",
        "Winterferien" => "Winter holidays",
        "Faschingsferien" | "Fastnachtsferien" => "Carnival holidays",
        "Osterferien" => "Easter holidays",
        "Frühjahrsferien" => "Spring holidays",
        "Pfingstferien" => "Whitsun holidays",
        "Sommerferien" => "Summer holidays",
        "Herbstferien" => "Autumn holidays",
        "Gründonnerstag" => "Maundy Thursday",
        other => other,
    }
}

/// The holiday's German name from the table, `state` the two-letter code ("BY").
fn builtin(date: NaiveDate, state: &str) -> Option<&'static str> {
    let y = date.year();
    let e = easter(y);
    let is = |s: &[&str]| s.contains(&state);
    let md = (date.month(), date.day());
    let fixed: Option<&'static str> = match md {
        (1, 1) => Some("Neujahr"),
        (1, 6) if is(&["BW", "BY", "ST"]) => Some("Heilige Drei Könige"),
        (3, 8) if is(&["BE", "MV"]) => Some("Frauentag"),
        (5, 1) => Some("Tag der Arbeit"),
        (8, 15) if is(&["SL", "BY"]) => Some("Mariä Himmelfahrt"),
        (9, 20) if is(&["TH"]) => Some("Weltkindertag"),
        (10, 3) => Some("Tag der Deutschen Einheit"),
        (10, 31) if is(&["BB", "MV", "SN", "ST", "TH", "HB", "HH", "NI", "SH"]) => Some("Reformationstag"),
        (11, 1) if is(&["BW", "BY", "NW", "RP", "SL"]) => Some("Allerheiligen"),
        (12, 25) => Some("1. Weihnachtstag"),
        (12, 26) => Some("2. Weihnachtstag"),
        _ => None,
    };
    if fixed.is_some() {
        return fixed;
    }
    let off = (date - e).num_days();
    let moving = match off {
        -2 => Some("Karfreitag"),
        // the Sundays are public holidays in Brandenburg only
        0 if is(&["BB"]) => Some("Ostersonntag"),
        1 => Some("Ostermontag"),
        39 => Some("Christi Himmelfahrt"),
        49 if is(&["BB"]) => Some("Pfingstsonntag"),
        50 => Some("Pfingstmontag"),
        60 if is(&["BW", "BY", "HE", "NW", "RP", "SL"]) => Some("Fronleichnam"),
        _ => None,
    };
    if moving.is_some() {
        return moving;
    }
    // Buß- und Bettag: the Wednesday before 23 November (Saxony)
    if is(&["SN"]) && date.month() == 11 && date.weekday() == Weekday::Wed {
        let nov23 = NaiveDate::from_ymd_opt(y, 11, 23).unwrap();
        if nov23 - date > Duration::zero() && nov23 - date <= Duration::days(7) {
            return Some("Buß- und Bettag");
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(y: i32, m: u32, dd: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, dd).unwrap()
    }

    #[test]
    fn known_dates() {
        assert_eq!(easter(2027), d(2027, 3, 28));
        assert_eq!(builtin(d(2027, 3, 26), "BY"), Some("Karfreitag"));
        assert_eq!(english("Karfreitag"), "Good Friday");
        assert_eq!(builtin(d(2027, 5, 27), "BY"), Some("Fronleichnam"));
        assert_eq!(builtin(d(2027, 5, 27), "HH"), None);
        assert_eq!(builtin(d(2026, 11, 18), "SN"), Some("Buß- und Bettag"));
        assert_eq!(builtin(d(2026, 12, 21), "BY"), None);
        assert_eq!(builtin(d(2027, 3, 28), "BY"), None);
        assert_eq!(builtin(d(2027, 3, 28), "BB"), Some("Ostersonntag"));
    }

    #[test]
    fn old_settings_name_the_state_alone() {
        let mut sc = Schedule { country: "DE".into(), state: "BY".into(), ..Default::default() };
        assert_eq!(region(&sc), "DE-BY");
        sc.state = "AT-TI".into();
        assert_eq!(region(&sc), "AT-TI");
        sc.state = String::new();
        sc.country = "at".into();
        assert_eq!(region(&sc), "AT");
    }

    #[test]
    fn entries_of_the_region_and_those_above_it() {
        let json = r#"[
          {"startDate":"2027-01-01","endDate":"2027-01-01","name":[{"language":"DE","text":"Neujahr"},{"language":"EN","text":"New Year's Day"}],"nationwide":true},
          {"startDate":"2027-08-08","endDate":"2027-08-08","name":[{"language":"DE","text":"Friedensfest"}],"nationwide":false,"subdivisions":[{"code":"DE-BY-AU"}]},
          {"startDate":"2027-08-15","endDate":"2027-08-15","name":[{"language":"DE","text":"Mariä Himmelfahrt"}],"nationwide":false,"subdivisions":[{"code":"DE-SL"},{"code":"DE-BY"}]},
          {"startDate":"2027-10-31","endDate":"2027-10-31","name":[{"language":"DE","text":"Reformationstag"}],"nationwide":false,"subdivisions":[{"code":"DE-SN"}]}
        ]"#;
        let by: Vec<String> = parse(json, "DE-BY").unwrap().iter().map(|e| e.de.clone()).collect();
        assert_eq!(by, ["Neujahr", "Mariä Himmelfahrt"]);
        let au: Vec<String> = parse(json, "DE-BY-AU").unwrap().iter().map(|e| e.de.clone()).collect();
        assert_eq!(au, ["Neujahr", "Friedensfest", "Mariä Himmelfahrt"]);
        let e = &parse(json, "DE").unwrap()[0];
        assert_eq!((e.name(Lang::De), e.name(Lang::En)), ("Neujahr".into(), "New Year's Day".into()));
    }

    #[test]
    fn school_holidays_join_over_weekends_and_holidays() {
        let p = |a: NaiveDate, b: NaiveDate, n: &str| Entry { from: a, to: b, de: n.into(), en: String::new(), local: n.into() };
        // BW 2027: Gründonnerstag, then Good Friday, the weekend, Easter Monday, the holidays
        let pieces = [p(d(2027, 3, 25), d(2027, 3, 25), "Gründonnerstag"), p(d(2027, 3, 30), d(2027, 4, 3), "Osterferien"), p(d(2027, 5, 18), d(2027, 5, 29), "Pfingstferien")];
        let off = |x: NaiveDate| matches!(x.weekday(), Weekday::Sat | Weekday::Sun) || builtin(x, "BW").is_some();
        let b = merge(&pieces, off, Lang::De);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].from, b[0].to, b[0].name.as_str()), (d(2027, 3, 25), d(2027, 4, 3), "Osterferien"));
        assert_eq!(merge(&pieces, off, Lang::En)[0].name, "Easter holidays");
        assert_eq!(b[1].name, "Pfingstferien");
    }
}
