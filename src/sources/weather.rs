//! Weather from Open-Meteo (free, no key, no account): four days, daily and hourly.
//! Either Open-Meteo's own model mix or the German weather service's ICON models
//! (ICON-D2 for Germany, ICON-EU, ICON global), served by Open-Meteo too.

use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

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

pub fn fetch(lat: f64, lon: f64, tz: &str, model: &str, days: u32) -> Result<Vec<Day>> {
    let body = super::get(&url(lat, lon, tz, model, days))?;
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

pub fn parse(json: &str) -> Result<Vec<Day>> {
    let r: Resp = serde_json::from_str(json).map_err(|e| anyhow!("Antwort von Open-Meteo unverständlich: {e}"))?;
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
    let body = super::get(&format!("https://geocoding-api.open-meteo.com/v1/search?name={q}&count=6&language=de&format=json"))?;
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

pub fn describe(code: i32) -> &'static str {
    match code {
        0 => "sonnig",
        1 => "heiter",
        2 => "wolkig",
        3 => "bedeckt",
        45 | 48 => "Nebel",
        51..=57 => "Nieselregen",
        61..=67 => "Regen",
        71..=77 => "Schnee",
        80..=82 => "Schauer",
        85 | 86 => "Schneeschauer",
        95..=99 => "Gewitter",
        _ => "",
    }
}

/// One line under the temperature: when it gets wet, or that it stays dry.
/// `from`/`to` are the hours of the day that matter (school morning: 7–19, afternoon: 13–21).
pub fn line(day: &Day, from: u32, to: u32) -> String {
    let hour = |h: &Hour| h.time.get(..2).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let wet: Vec<u32> = day.hours.iter().filter(|h| (from..=to).contains(&hour(h)) && is_wet(h)).map(hour).collect();
    let what = if is_snow(day.code) || day.hours.iter().any(|h| is_snow(h.code)) { "Schnee" } else { "Regen" };
    let mut s = match (wet.first(), wet.last()) {
        // a wet day code with no wet hour in the window would read "Schauer, trocken"
        (None, _) | (_, None) if matches!(day.code, 51..=99) => "meist trocken".to_string(),
        (None, _) | (_, None) => format!("{}, trocken", describe(day.code)),
        (Some(&a), Some(&b)) if a <= from && b >= to => format!("{what} den ganzen Tag"),
        (Some(&a), Some(&b)) if a <= from => format!("{what} bis {} Uhr", b + 1),
        (Some(&a), Some(&b)) if b >= to => format!("{what} ab {a} Uhr"),
        (Some(&a), Some(&b)) => format!("{what} {a}–{} Uhr", b + 1),
    };
    if !wet.is_empty() && what == "Regen" {
        s.push_str(" · Schirm");
    }
    if day.tmin <= 0.0 && day.tmax > 0.0 {
        s = format!("früh {}° · {s}", day.tmin.round() as i32);
    }
    s
}
