//! Weather from Open-Meteo (free, no key, no account): four days, daily and hourly.
//! Either Open-Meteo's own model mix or the German weather service's ICON models
//! (ICON-D2 for Germany, ICON-EU, ICON global), served by Open-Meteo too.

use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::i18n::Lang;
use crate::info::{HourCast, Sky};

/// Settings value for the DWD ICON models.
pub const MODEL_DWD: &str = "dwd";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hour {
    /// "HH:MM" local
    pub time: String,
    pub code: i32,
    pub temp: f32,
    pub precip_prob: i32,
    /// false between sunset and sunrise; None in older cached data
    #[serde(default)]
    pub day: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Day {
    pub date: NaiveDate,
    /// WMO weather code
    pub code: i32,
    pub tmax: f32,
    pub tmin: f32,
    pub precip_prob: i32,
    pub precip_sum: f32,
    pub hours: Vec<Hour>,
    /// "HH:MM" local; None in older cached data
    #[serde(default)]
    pub sunrise: Option<String>,
    #[serde(default)]
    pub sunset: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Place {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub region: String,
    pub country: String,
}

#[derive(Deserialize)]
struct Resp {
    daily: Daily,
    hourly: Hourly,
}
#[derive(Deserialize)]
struct Daily {
    time: Vec<String>,
    weather_code: Vec<Option<i32>>,
    temperature_2m_max: Vec<Option<f32>>,
    temperature_2m_min: Vec<Option<f32>>,
    precipitation_probability_max: Vec<Option<i32>>,
    precipitation_sum: Vec<Option<f32>>,
    #[serde(default)]
    sunrise: Vec<Option<String>>,
    #[serde(default)]
    sunset: Vec<Option<String>>,
}
#[derive(Deserialize)]
struct Hourly {
    time: Vec<String>,
    weather_code: Vec<Option<i32>>,
    temperature_2m: Vec<Option<f32>>,
    precipitation_probability: Vec<Option<i32>>,
    #[serde(default)]
    is_day: Vec<Option<i32>>,
}

/// `model`: `MODEL_DWD` for the DWD ICON endpoint, anything else for Open-Meteo's best match.
/// The model for a place: the German service's ICON covers Europe only, elsewhere
/// Open-Meteo picks one.
pub fn model_for(model: &str, lat: f64, lon: f64) -> &str {
    let europe = (29.0..=71.0).contains(&lat) && (-24.0..=46.0).contains(&lon);
    if model == MODEL_DWD && !europe {
        ""
    } else {
        model
    }
}

pub fn url(lat: f64, lon: f64, tz: &str, model: &str, days: u32) -> String {
    let endpoint = if model == MODEL_DWD { "dwd-icon" } else { "forecast" };
    format!(
        "https://api.open-meteo.com/v1/{endpoint}?latitude={lat:.4}&longitude={lon:.4}\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max,precipitation_sum,sunrise,sunset\
         &hourly=weather_code,temperature_2m,precipitation_probability,is_day&forecast_days={days}&timezone={}",
        tz.replace('/', "%2F")
    )
}

/// Open-Meteo's hosts: the forecast and the sea.
pub const HOSTS: &[&str] = &["api.open-meteo.com", "marine-api.open-meteo.com"];

pub fn fetch(c: &super::registry::Client, lat: f64, lon: f64, tz: &str, model: &str, days: u32) -> Result<Vec<Day>> {
    let body = c.read(&url(lat, lon, tz, model, days))?;
    parse(&body)
}

/// Up to `count` hours from `from` on, `step` hours apart, as the strip under the day's weather shows them.
pub fn hours(day: &Day, from: u32, step: u32, count: usize) -> Vec<HourCast> {
    let hour = |h: &Hour| h.time.get(..2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    (0..count as u32)
        .map(|i| from + i * step)
        .filter(|h| *h < 24)
        .filter_map(|h| day.hours.iter().find(|x| hour(x) == h))
        .map(|h| HourCast { hour: hour(h), sky: sky_at(h.code, h.day.unwrap_or(true)), temp: h.temp.round() as i32 })
        .collect()
}

/// Like `sky`, but a clear or lightly clouded night gets the moon instead of the sun.
pub fn sky_at(code: i32, day: bool) -> Sky {
    match (sky(code), day) {
        (Sky::Sun, false) => Sky::Moon,
        (Sky::SunCloud, false) => Sky::MoonCloud,
        (s, _) => s,
    }
}

/// The sea's surface temperature per day from Open-Meteo's marine forecast (no key). Inland
/// it answers with nulls, so a place away from the sea gets an empty list.
pub fn sea_url(lat: f64, lon: f64, tz: &str, days: u32) -> String {
    format!(
        "https://marine-api.open-meteo.com/v1/marine?latitude={lat:.4}&longitude={lon:.4}\
         &daily=sea_surface_temperature_max&forecast_days={days}&timezone={}",
        tz.replace('/', "%2F")
    )
}

pub fn fetch_sea(c: &super::registry::Client, lat: f64, lon: f64, tz: &str, days: u32) -> Result<Vec<(NaiveDate, f32)>> {
    parse_sea(&c.read(&sea_url(lat, lon, tz, days))?)
}

pub fn parse_sea(json: &str) -> Result<Vec<(NaiveDate, f32)>> {
    #[derive(Deserialize)]
    struct R {
        daily: D,
    }
    #[derive(Deserialize)]
    struct D {
        time: Vec<String>,
        sea_surface_temperature_max: Vec<Option<f32>>,
    }
    let r: R = serde_json::from_str(json).map_err(|e| anyhow!(tr!("Open-Meteo sent an answer that could not be read: {e}", "Antwort von Open-Meteo unverständlich: {e}")))?;
    Ok(r.daily
        .time
        .iter()
        .zip(r.daily.sea_surface_temperature_max)
        .filter_map(|(t, v)| Some((NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()?, v?)))
        .collect())
}

/// The water on `target`, else on the last day the forecast reaches (the sea changes slowly).
pub fn sea_on(sea: &[(NaiveDate, f32)], target: NaiveDate) -> Option<i32> {
    sea.iter().find(|(d, _)| *d == target).or_else(|| sea.iter().filter(|(d, _)| *d <= target).last()).map(|(_, t)| t.round() as i32)
}

pub fn parse(json: &str) -> Result<Vec<Day>> {
    let r: Resp = serde_json::from_str(json).map_err(|e| anyhow!(tr!("Open-Meteo sent an answer that could not be read: {e}", "Antwort von Open-Meteo unverständlich: {e}")))?;
    let mut days = vec![];
    for (i, t) in r.daily.time.iter().enumerate() {
        let date = NaiveDate::parse_from_str(t, "%Y-%m-%d")?;
        let g = |v: &Vec<Option<f32>>| v.get(i).copied().flatten().unwrap_or(0.0);
        let gi = |v: &Vec<Option<i32>>| v.get(i).copied().flatten().unwrap_or(0);
        // "2026-12-20T08:12" → "8:12"
        let clock = |v: &Vec<Option<String>>| v.get(i).cloned().flatten().and_then(|t| t.get(11..16).map(|c| c.trim_start_matches('0').to_string()));
        let hours = r
            .hourly
            .time
            .iter()
            .enumerate()
            .filter(|(_, ht)| ht.starts_with(t.as_str()))
            .map(|(j, ht)| Hour {
                time: ht.get(11..16).unwrap_or("").to_string(),
                code: r.hourly.weather_code.get(j).copied().flatten().unwrap_or(0),
                temp: r.hourly.temperature_2m.get(j).copied().flatten().unwrap_or(0.0),
                precip_prob: r.hourly.precipitation_probability.get(j).copied().flatten().unwrap_or(0),
                day: r.hourly.is_day.get(j).copied().flatten().map(|v| v != 0),
            })
            .collect();
        days.push(Day {
            date,
            code: gi(&r.daily.weather_code),
            tmax: g(&r.daily.temperature_2m_max),
            tmin: g(&r.daily.temperature_2m_min),
            precip_prob: gi(&r.daily.precipitation_probability_max),
            precip_sum: g(&r.daily.precipitation_sum),
            hours,
            sunrise: clock(&r.daily.sunrise),
            sunset: clock(&r.daily.sunset),
        });
    }
    Ok(days)
}

/// Place search for the settings page.
pub fn geocode(name: &str) -> Result<Vec<Place>> {
    // UTF-8 bytes percent-escaped (the API wants the bytes, not code points)
    let q: String = name
        .trim()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else if b == b' ' { "+".into() } else { format!("%{b:02X}") })
        .collect();
    let c = super::registry::Client::fixed(&["geocoding-api.open-meteo.com"]);
    let body = c.read(&format!("https://geocoding-api.open-meteo.com/v1/search?name={q}&count=6&language=de&format=json"))?;
    #[derive(Deserialize)]
    struct R {
        #[serde(default)]
        results: Vec<Hit>,
    }
    #[derive(Deserialize)]
    struct Hit {
        name: String,
        latitude: f64,
        longitude: f64,
        #[serde(default)]
        admin1: String,
        #[serde(default)]
        country: String,
    }
    let r: R = serde_json::from_str(&body)?;
    Ok(r.results.into_iter().map(|h| Place { name: h.name, lat: h.latitude, lon: h.longitude, region: h.admin1, country: h.country }).collect())
}

/// WMO code → the icons the layouts know.
pub fn sky(code: i32) -> Sky {
    match code {
        0 | 1 => Sky::Sun,
        2 => Sky::SunCloud,
        3 | 45 | 48 => Sky::Cloud,
        c if is_snow(c) => Sky::Snow,
        _ => Sky::Rain, // drizzle, rain, showers, thunder
    }
}

pub fn is_snow(code: i32) -> bool {
    matches!(code, 71..=77 | 85 | 86)
}

fn is_wet(h: &Hour) -> bool {
    h.precip_prob >= 50 || matches!(h.code, 51..=99)
}

pub fn describe(code: i32, l: Lang) -> String {
    match code {
        0 => tr_in!(l, "sunny", "sonnig"),
        1 => tr_in!(l, "mostly sunny", "heiter"),
        2 => tr_in!(l, "partly cloudy", "wolkig"),
        3 => tr_in!(l, "overcast", "bedeckt"),
        45 | 48 => tr_in!(l, "fog", "Nebel"),
        51..=57 => tr_in!(l, "drizzle", "Nieselregen"),
        61..=67 => tr_in!(l, "rain", "Regen"),
        71..=77 => tr_in!(l, "snow", "Schnee"),
        80..=82 => tr_in!(l, "showers", "Schauer"),
        85 | 86 => tr_in!(l, "snow showers", "Schneeschauer"),
        95..=99 => tr_in!(l, "thunderstorms", "Gewitter"),
        _ => String::new(),
    }
}

/// One line under the temperature: when it gets wet, or that it stays dry.
/// `from`/`to` are the hours of the day that matter (school morning: 7–19, afternoon: 13–21).
pub fn line(day: &Day, from: u32, to: u32, l: Lang) -> String {
    let hour = |h: &Hour| h.time.get(..2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let wet: Vec<u32> = day.hours.iter().filter(|h| (from..=to).contains(&hour(h)) && is_wet(h)).map(hour).collect();
    let snow = is_snow(day.code) || day.hours.iter().any(|h| is_snow(h.code));
    let what = if snow { tr_in!(l, "Snow", "Schnee") } else { tr_in!(l, "Rain", "Regen") };
    let mut s = match (wet.first(), wet.last()) {
        // a wet day code with no wet hour in the window would read "Schauer, trocken"
        (None, _) | (_, None) if matches!(day.code, 51..=99) => tr_in!(l, "mostly dry", "meist trocken"),
        (None, _) | (_, None) => {
            let d = describe(day.code, l);
            tr_in!(l, "{d}, dry", "{d}, trocken")
        }
        (Some(&a), Some(&b)) if a <= from && b >= to => tr_in!(l, "{what} all day", "{what} den ganzen Tag"),
        (Some(&a), Some(&b)) if a <= from => {
            let b = b + 1;
            tr_in!(l, "{what} until {b}:00", "{what} bis {b} Uhr")
        }
        (Some(&a), Some(&b)) if b >= to => tr_in!(l, "{what} from {a}:00", "{what} ab {a} Uhr"),
        (Some(&a), Some(&b)) => {
            let b = b + 1;
            tr_in!(l, "{what} {a}:00–{b}:00", "{what} {a}–{b} Uhr")
        }
    };
    if !wet.is_empty() && !snow {
        s.push_str(&tr_in!(l, " · umbrella", " · Schirm"));
    }
    if day.tmin <= 0.0 && day.tmax > 0.0 {
        let t = day.tmin.round() as i32;
        s = tr_in!(l, "morning {t}° · {s}", "früh {t}° · {s}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(code: i32, wet_from: u32, wet_to: u32) -> Day {
        let hours = (0..24)
            .map(|h| Hour { time: format!("{h:02}:00"), code: if (wet_from..wet_to).contains(&h) { 61 } else { 3 }, temp: 5.0, precip_prob: if (wet_from..wet_to).contains(&h) { 80 } else { 0 }, day: None })
            .collect();
        Day { date: NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), code, tmax: 6.0, tmin: 2.0, precip_prob: 80, precip_sum: 3.0, hours, sunrise: None, sunset: None }
    }

    #[test]
    fn sea_temperature() {
        let d = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let sea = parse_sea(r#"{"latitude":39.4,"daily":{"time":["2026-12-21","2026-12-22","2026-12-23"],"sea_surface_temperature_max":[16.2,15.6,null]}}"#).unwrap();
        assert_eq!(sea, vec![(d("2026-12-21"), 16.2), (d("2026-12-22"), 15.6)]);
        assert_eq!(sea_on(&sea, d("2026-12-21")), Some(16));
        // past the forecast: its last day
        assert_eq!(sea_on(&sea, d("2027-01-04")), Some(16));
        assert_eq!(sea_on(&sea, d("2026-12-20")), None);
        // inland: all null
        let inland = parse_sea(r#"{"daily":{"time":["2026-12-21"],"sea_surface_temperature_max":[null]}}"#).unwrap();
        assert!(inland.is_empty());
    }

    #[test]
    fn line_in_both_languages() {
        let d = day(61, 14, 24);
        assert_eq!(line(&d, 7, 19, Lang::De), "Regen ab 14 Uhr · Schirm");
        assert_eq!(line(&d, 7, 19, Lang::En), "Rain from 14:00 · umbrella");
        let d = day(61, 10, 13);
        assert_eq!(line(&d, 7, 19, Lang::De), "Regen 10–13 Uhr · Schirm");
        assert_eq!(line(&d, 7, 19, Lang::En), "Rain 10:00–13:00 · umbrella");
        let d = day(3, 0, 0);
        assert_eq!(line(&d, 7, 19, Lang::De), "bedeckt, trocken");
        assert_eq!(line(&d, 7, 19, Lang::En), "overcast, dry");
    }
}
