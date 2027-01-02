//! Information on the picture: timetables, substitutions, homework, the adults' appointments
//! and the weather, in a column of tiles beside the photo.
//!
//! One layout, for a landscape panel (2560×1440): the photo 1920×1440 (4:3) and a 640 px
//! column on the right (the timetable of the next school day in the afternoon and on free
//! days, afternoons also the homework). A day with nothing to tell gets the photo alone,
//! the weather in a small box in its corner (`render_overlay`).
//!
//! `DayData` comes from the sources (Untis, iCal calendars, weather); `placeholder()` makes up
//! a school day while nothing is set up.
//!
//! Text is drawn with Fira Sans (OFL, see fonts/) straight in the measured ink colours and
//! without anti-aliasing, so the dither leaves it crisp.

use ab_glyph::{point, Font, FontRef, Glyph, PxScale, ScaleFont};
use anyhow::Result;
use chrono::{Datelike, NaiveDate, Weekday};
use image::{imageops, Rgb, RgbImage};
use serde::Serialize;
use std::path::Path;

use crate::db::Crop;
use crate::i18n::{self, Lang};
use crate::render::{self, Rendered};
use crate::settings::{Display, Tone};

static REGULAR: &[u8] = include_bytes!("../fonts/FiraSans-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../fonts/FiraSans-Bold.ttf");

/// Bump when the placeholder data or the drawing changes, so cached renders are redone.
pub const VERSION: u32 = 23;

/// Where the information goes: on a landscape panel a 640 px column of tiles beside a 4:3
/// photo; on a portrait panel the same tiles in a strip of two columns below the photo. The
/// same tiles both ways; whether a picture gets them at all is `layout_for`'s answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Quarter,
    Strip,
}

impl Layout {
    pub fn key(self) -> &'static str {
        match self {
            Layout::Quarter => "quarter",
            Layout::Strip => "strip",
        }
    }
    pub fn parse(s: &str) -> Option<Layout> {
        match s {
            "quarter" => Some(Layout::Quarter),
            "strip" => Some(Layout::Strip),
            _ => None,
        }
    }
    /// The cutout format the photo wants. Upright it is the photo's portrait cutout, trimmed
    /// around its centre to the room above the strip.
    pub fn format(self) -> &'static str {
        match self {
            Layout::Quarter => "wide",
            Layout::Strip => "full_portrait",
        }
    }
    /// The photo's region (x, y, w, h) on the logical panel (2560×1440 or 1440×2560).
    fn photo_rect(self) -> (u32, u32, u32, u32) {
        match self {
            Layout::Quarter => (0, 0, 1920, 1440),
            Layout::Strip => (0, 0, 1440, 1520),
        }
    }
    fn info_rect(self) -> (u32, u32, u32, u32) {
        match self {
            Layout::Quarter => (1920, 0, 640, 1440),
            Layout::Strip => (0, 1520, 1440, 1040),
        }
    }
    /// The columns the tiles go into, inside `info_rect`: weather and timetable in the first,
    /// homework and calendar after them, or in the second when there is one.
    fn columns(self) -> Vec<(u32, u32, u32, u32)> {
        match self {
            Layout::Quarter => vec![self.info_rect()],
            Layout::Strip => vec![(0, 1524, 720, 1036), (720, 1524, 720, 1036)],
        }
    }
    /// The hairline between photo and information (x, y, w, h).
    fn hairline(self) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.info_rect();
        match self {
            Layout::Quarter => (x as i32, 0, 4, h as i32),
            Layout::Strip => (0, y as i32, w as i32, 4),
        }
    }
}

/// Which picture gets the column: with the setting "auto" any day that has something to show
/// (lessons, appointments, homework; the weather alone goes on the photo as an overlay),
/// "quarter" every picture, "none" no picture. A portrait panel gets the strip instead of the
/// column. Older settings name layouts that no longer exist; they mean "auto".
pub fn layout_for(setting: &str, d: &DayData, portrait: bool) -> Option<Layout> {
    let layout = if portrait { Layout::Strip } else { Layout::Quarter };
    match setting {
        "none" => None,
        "quarter" => Some(layout),
        _ => d.has_content().then_some(layout),
    }
}

// -- data ------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Status {
    Normal,
    Cancelled,
    Substitution,
    Changed,
}

#[derive(Clone, Debug, Serialize)]
pub struct Lesson {
    pub subject: String,
    pub status: Status,
    /// The period's number in the school's grid (a day may start with the 2nd).
    #[serde(skip)]
    pub no: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Kid {
    pub name: String,
    /// One entry per period, in order. Empty on a day without school.
    pub lessons: Vec<Lesson>,
    /// One line that says what matters today ("3. Stunde entfällt → erst 9:40 los").
    pub note: Option<(Status, String)>,
    pub homework: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
pub enum Sky {
    Sun,
    /// sun behind a cloud
    SunCloud,
    Cloud,
    Rain,
    Snow,
    /// clear night
    Moon,
    MoonCloud,
}

/// One point of the hourly forecast, for the little strip under the day's weather.
#[derive(Clone, Debug, Serialize)]
pub struct HourCast {
    /// hour of the day, 0–23
    pub hour: u32,
    pub sky: Sky,
    pub temp: i32,
}

#[derive(Clone, Debug, Serialize)]
pub struct Weather {
    pub sky: Sky,
    pub temp: i32,
    pub line: String,
    /// The next hours, usually six two hours apart; empty when unknown.
    pub hours: Vec<HourCast>,
    /// The second place (the holiday's), one line.
    pub away: Option<Away>,
    /// Sunrise and sunset, "8:12" and "16:30".
    pub sun: Option<(String, String)>,
    /// The bins: "Morgen: Restmüll · Wertstoff Mo 5.1.".
    pub waste: Option<WasteLine>,
    /// Ski resorts, name and snow line: ("Sölden", "130 cm Berg · 20 cm Tal · neu 15 cm · Lifte 28/31")
    pub ski: Vec<(String, String)>,
    /// The holiday under way or next to come (in full), a second one close behind and the
    /// next school holidays (countdowns), by their first day.
    pub trips: Vec<TripView>,
    /// The frame's battery as last reported, with the days it should still last.
    pub battery: Option<Battery>,
}

/// The bins' line: the pickup of today or tomorrow in bold ("Morgen: Restmüll", empty when
/// none), then the later ones ("Wertstoff Mo 5.1. · Papier Mi 7.1.").
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct WasteLine {
    pub soon: String,
    pub rest: String,
}

impl WasteLine {
    /// The whole line as one text.
    pub fn text(&self) -> String {
        match (self.soon.is_empty(), self.rest.is_empty()) {
            (false, false) => format!("{} · {}", self.soon, self.rest),
            (false, true) => self.soon.clone(),
            _ => self.rest.clone(),
        }
    }
}

/// The battery as the picture shows it, in the corner of the weather: the icon filled to `pct`
/// (steps of 5 %), beside it the days left at the current schedule.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Battery {
    pub pct: u8,
    pub days: u32,
    pub charging: bool,
}

impl Battery {
    /// "15 d"; nothing while charging (the icon shows a bolt).
    fn label(&self) -> String {
        let d = self.days;
        if self.charging { String::new() } else { trh!("{d} d", "{d} T") }
    }
    fn low(&self) -> bool {
        !self.charging && self.days <= 5
    }
}

/// The next holiday as the tile shows it.
#[derive(Clone, Debug, Serialize)]
pub struct TripView {
    /// "Skiurlaub Sölden"
    pub title: String,
    /// "noch 12 Tage", "morgen geht's los", "Tag 3 von 7"
    pub when: String,
    /// The weather there: "Sa 2.1.: -8 bis -2° Schnee", "heute dort 4 bis 9° bewölkt".
    pub weather: Option<(Sky, String)>,
    /// Its ski resorts, as in `Weather::ski`.
    pub ski: Vec<(String, String)>,
    /// Reminders due now: "Skipässe kaufen".
    pub todo: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Away {
    pub place: String,
    pub sky: Sky,
    pub temp: i32,
    pub line: String,
}

/// A multi-day entry in the coming days: "Alex · Dienstreise Berlin · bis Mi 23.12."
#[derive(Clone, Debug, Serialize)]
pub struct Span {
    /// whose calendar
    pub who: String,
    pub text: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

impl Span {
    /// "bis Mi 23.12." once it runs, else "Do 24.–Sa 26.12." (in the household language).
    pub fn when(&self, today: NaiveDate) -> String {
        self.when_in(today, i18n::household())
    }

    /// As `when`, in the given language: "until Wed 23 Dec", "Thu 24–Sat 26 Dec".
    pub fn when_in(&self, today: NaiveDate, l: Lang) -> String {
        let to = short_date_in(self.to, l);
        if self.from <= today && self.to == today {
            tr_in!(l, "until today", "bis heute")
        } else if self.from <= today && self.to == today + chrono::Duration::days(1) {
            tr_in!(l, "until tomorrow", "bis morgen")
        } else if self.from <= today {
            tr_in!(l, "until {to}", "bis {to}")
        } else if self.from.month() == self.to.month() {
            let (wd, day) = (weekday_short(self.from, l), self.from.day());
            tr_in!(l, "{wd} {day}–{to}", "{wd} {day}.–{to}")
        } else {
            let from = short_date_in(self.from, l);
            format!("{from}–{to}")
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub time: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DayData {
    pub date: NaiveDate,
    pub weather: Weather,
    pub kids: Vec<Kid>,
    pub events: Vec<Event>,
    /// The afternoon picture: homework, and tomorrow instead of today's changes.
    pub afternoon: bool,
    /// The evening picture (an afternoon one, later): nothing of today left, the next school
    /// day's timetable, tomorrow's weather and appointments.
    pub evening: bool,
    /// Multi-day entries of the next days (calendars that allow it), for "Die nächsten Tage".
    pub spans: Vec<Span>,
    /// The next day with lessons after this one (the afternoon shows its timetable), if any
    /// within a week.
    pub next_school: Option<Box<DayData>>,
    /// The next day, as far as the sources know it (its own `tomorrow` is None).
    pub tomorrow: Option<Box<DayData>>,
    /// The household's tiles for the column, in order (#68); empty: `DEFAULT_COLUMN`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub column: Vec<ColTile>,
    /// What is cooked today, for the tile `rahmen.recipe`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dish: Option<crate::recipes::Recipe>,
    /// For the age of a tile from outside ("from 14:05").
    #[serde(skip)]
    pub tz: chrono_tz::Tz,
    /// The picture's time (its slot), for whether a tile from outside counts as old; that
    /// goes into the render key as `stale_from`.
    #[serde(skip)]
    pub at: i64,
    /// Tiles from outside that are old at `at`, with the time of their last delivery.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stale_from: Vec<(String, i64)>,
}

/// A tile of the column: one of the column's own (`rahmen.weather` …), or any other tile with
/// what it holds right now (None: nothing delivered yet, it is left out).
#[derive(Clone, Debug)]
pub struct ColTile {
    pub key: String,
    /// Never dropped when space runs out.
    pub keep: bool,
    pub tile: Option<crate::tiles::Tile>,
}

/// For the render key: what the tile shows at the picture's time, not when it was last
/// delivered, so an identical delivery keeps the prepared picture and a tile turning old
/// makes a new one (with its "from …").
impl Serialize for ColTile {
    fn serialize<S: serde::Serializer>(&self, se: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = se.serialize_struct("ColTile", 3)?;
        st.serialize_field("key", &self.key)?;
        st.serialize_field("keep", &self.keep)?;
        st.serialize_field("shows", &self.tile.as_ref().map(|t| (&t.label, &t.body, &t.summary)))?;
        st.end()
    }
}

impl ColTile {
    pub fn own(key: &str) -> bool {
        DEFAULT_COLUMN.contains(&key) || key == RECIPE
    }
}

impl DayData {
    /// Whether the column would say anything beyond the weather: lessons or appointments of
    /// the day it shows, in the afternoon homework and the next school day, and multi-day
    /// entries coming up.
    /// Marks the evening picture: today's appointments are over, so they go.
    pub fn evening(mut self, on: bool) -> Self {
        if on {
            self.evening = true;
            self.afternoon = true;
            self.events.clear();
            // tomorrow's weather, as its morning picture would show it
            if let Some(t) = &self.tomorrow {
                let waste = self.weather.waste.take();
                let battery = self.weather.battery;
                self.weather = Weather { waste, battery, ..t.weather.clone() };
            }
        }
        self
    }

    /// Whether a tile of the column has something to say; the weather alone goes on the photo.
    pub fn has_content(&self) -> bool {
        self.entries().iter().any(|e| self.says(e))
    }

    fn says(&self, e: &ColTile) -> bool {
        let lessons = |d: &DayData| d.kids.iter().any(|k| !k.lessons.is_empty());
        let next = self.tomorrow.as_deref();
        match e.key.as_str() {
            "rahmen.weather" => false,
            "rahmen.timetable" if self.afternoon => next.is_some_and(lessons) || self.next_school.as_deref().is_some_and(lessons),
            "rahmen.timetable" => lessons(self) || next.is_some_and(lessons),
            "rahmen.homework" => self.afternoon && self.kids.iter().any(|k| !k.homework.is_empty()),
            "rahmen.calendar" => !self.spans.is_empty() || !self.events.is_empty() || (self.afternoon && next.is_some_and(|t| !t.events.is_empty())),
            RECIPE => self.dish.is_some(),
            _ => e.tile.is_some(),
        }
    }

    /// The column's tiles: the household's, else the column's own four, all kept.
    pub fn entries(&self) -> Vec<ColTile> {
        if !self.column.is_empty() {
            return self.column.clone();
        }
        DEFAULT_COLUMN.iter().map(|k| ColTile { key: k.to_string(), keep: true, tile: None }).collect()
    }
}

const WEEKDAYS_DE: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
const WEEKDAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The weekday, short: "Di" / "Tue".
pub fn weekday_short(d: NaiveDate, l: Lang) -> &'static str {
    let i = d.weekday().num_days_from_monday() as usize;
    match l {
        Lang::De => WEEKDAYS_DE[i],
        Lang::En => WEEKDAYS_EN[i],
    }
}

/// "Di 12.1." / "Tue 12 Jan".
pub fn short_date_in(d: NaiveDate, l: Lang) -> String {
    let (wd, day) = (weekday_short(d, l), d.day());
    match l {
        Lang::De => format!("{wd} {day}.{}.", d.month()),
        Lang::En => format!("{wd} {day} {}", MONTHS_EN[d.month0() as usize]),
    }
}

/// `short_date_in` in the household language (the picture's).
pub fn short_date(d: NaiveDate) -> String {
    short_date_in(d, i18n::household())
}

/// A made-up lesson: the German abbreviation, in English the usual English one.
fn lesson(s: &str, st: Status) -> Lesson {
    let en = match s {
        "D" => "En",
        "M" => "Ma",
        "E" => "Fr",
        "Sp" => "PE",
        "Ku" => "Art",
        "Ge" => "Hi",
        "Rel" => "RE",
        "HSU" => "Sci",
        other => other,
    };
    let subject = if i18n::household() == Lang::En { en } else { s };
    Lesson { subject: subject.into(), status: st, no: 0 }
}

/// A made-up school day, so the layouts can be judged before anything is connected.
/// `afternoon` adds homework and tomorrow's outlook; `school` forces a school day (demo on a weekend).
pub fn placeholder(date: NaiveDate, afternoon: bool, school: bool) -> DayData {
    use Status::*;
    let school = school || !matches!(date.weekday(), Weekday::Sat | Weekday::Sun);
    let mut kids = vec![
        Kid {
            name: "Mia".into(),
            lessons: vec![lesson("D", Normal), lesson("M", Normal), lesson("E", Cancelled), lesson("Bio", Normal), lesson("Sp", Normal), lesson("Sp", Normal)],
            note: Some((Cancelled, trh!("period 3 cancelled · starts 9:40", "3. Stunde entfällt · erst 9:40 los"))),
            homework: vec![trh!("Maths p. 42, no. 3–6", "Mathe S. 42, Nr. 3–6"), trh!("French vocabulary unit 4", "Englisch Vokabeln Unit 4")],
        },
        Kid {
            name: "Ben".into(),
            lessons: vec![lesson("M", Normal), lesson("D", Normal), lesson("Ku", Normal), lesson("Ku", Normal), lesson("Ge", Substitution), lesson("E", Normal)],
            note: Some((Substitution, trh!("period 5 covered by Ms Koch", "5. Stunde Vertretung Frau Koch"))),
            homework: vec![trh!("English reading log", "Deutsch Lesetagebuch")],
        },
        Kid {
            name: "Lea".into(),
            lessons: vec![lesson("Rel", Normal), lesson("D", Normal), lesson("M", Normal), lesson("Mu", Changed), lesson("HSU", Normal)],
            note: Some((Changed, trh!("period 4 in room 12", "4. Stunde in Raum 12"))),
            homework: vec![],
        },
    ];
    for k in &mut kids {
        for (i, l) in k.lessons.iter_mut().enumerate() {
            l.no = i as u32 + 1;
        }
    }
    if !school {
        for k in &mut kids {
            k.lessons.clear();
            k.note = None;
        }
    }
    if !afternoon {
        for k in &mut kids {
            k.homework.clear();
        }
    }
    let hc = |hour: u32, sky: Sky, temp: i32| HourCast { hour, sky, temp };
    let weather = if afternoon {
        let hours = vec![hc(14, Sky::Rain, 4), hc(16, Sky::Cloud, 3), hc(18, Sky::Cloud, 2), hc(20, Sky::Moon, 1), hc(22, Sky::Snow, 0)];
        let waste = WasteLine { soon: trh!("Tomorrow: Recycling", "Morgen: Wertstoff"), rest: trh!("General waste Fri 9 Jan", "Restmüll Fr 9.1.") };
        Weather { sky: Sky::Cloud, temp: 4, line: trh!("dry in the evening", "abends trocken"), hours, away: None, sun: Some(("8:12".into(), "16:30".into())), waste: Some(waste), ski: vec![], trips: vec![], battery: None }
    } else {
        let hours = vec![hc(8, Sky::Sun, -1), hc(10, Sky::SunCloud, 1), hc(12, Sky::Cloud, 3), hc(14, Sky::Rain, 3), hc(16, Sky::Rain, 2), hc(18, Sky::Cloud, 1)];
        let trip = TripView {
            title: trh!("Ski trip Sölden", "Skiurlaub Sölden"),
            when: trh!("in 13 days", "noch 13 Tage"),
            weather: Some((Sky::Snow, trh!("Sat 2 Jan: -8 to -2° snow", "Sa 2.1.: -8 bis -2° Schnee"))),
            ski: vec![("Sölden".to_string(), trh!("130 cm top · 20 cm base · 15 cm fresh · lifts 28/31", "130 cm Berg · 20 cm Tal · neu 15 cm · Lifte 28/31"))],
            todo: vec![trh!("Buy ski passes online", "Skipässe online kaufen")],
        };
        let waste = WasteLine { soon: trh!("Today: General waste", "Heute: Restmüll"), rest: trh!("Paper Wed 7 Jan", "Papier Mi 7.1.") };
        Weather { sky: Sky::Rain, temp: 3, line: trh!("Rain from 14:00 · umbrella", "Regen ab 14 Uhr · Schirm"), hours, away: None, sun: Some(("8:12".into(), "16:30".into())), waste: Some(waste), ski: vec![], trips: vec![trip], battery: None }
    };
    let events = vec![
        Event { time: "12:30".into(), text: trh!("Dentist Alex", "Zahnarzt Alex") },
        Event { time: "18:00".into(), text: trh!("Parents' evening Ben", "Elternabend Ben") },
    ];
    let tomorrow = {
        let t = date + chrono::Duration::days(1);
        let school_t = !matches!(t.weekday(), Weekday::Sat | Weekday::Sun);
        let l = |v: Vec<Lesson>| if school_t { v } else { vec![] };
        Box::new(DayData {
            date: t,
            weather: Weather { sky: Sky::Sun, temp: 8, line: trh!("sunny, cold", "sonnig, kalt"), hours: vec![], away: None, sun: None, waste: None, ski: vec![], trips: vec![], battery: None },
            kids: vec![
                Kid {
                    name: "Mia".into(),
                    lessons: l(vec![lesson("M", Normal), lesson("D", Normal), lesson("Sp", Normal), lesson("Sp", Normal), lesson("E", Normal), lesson("Mu", Normal)]),
                    note: None,
                    homework: vec![],
                },
                Kid {
                    name: "Ben".into(),
                    lessons: l(vec![lesson("E", Cancelled), lesson("D", Normal), lesson("M", Normal), lesson("Ge", Normal), lesson("Bio", Normal), lesson("Ku", Normal), lesson("Ku", Normal)]),
                    note: school_t.then(|| (Cancelled, trh!("period 1 cancelled · starts 8:35", "1. Stunde entfällt · erst 8:35 los"))),
                    homework: vec![],
                },
                Kid {
                    name: "Lea".into(),
                    lessons: l(vec![lesson("D", Normal), lesson("M", Normal), lesson("Sp", Changed), lesson("Sp", Changed), lesson("Rel", Normal)]),
                    note: school_t.then(|| (Changed, trh!("PE · gym bag", "Sport · Turnbeutel"))),
                    homework: vec![],
                },
            ],
            events: vec![Event { time: "9:00".into(), text: trh!("Paediatrician Anna", "Kinderarzt Anna") }],
            afternoon: false,
            evening: false,
            tomorrow: None,
            spans: vec![],
            next_school: None,
            column: vec![],
            dish: None,
            tz: chrono_tz::UTC,
            at: 0,
            stale_from: vec![],
        })
    };
    let d = |n: i64| date + chrono::Duration::days(n);
    let spans = vec![
        Span { who: "Alex".into(), text: trh!("Business trip Hamburg", "Dienstreise Hamburg"), from: d(-1), to: d(1) },
        Span { who: "Ben".into(), text: trh!("School trip Lake Constance", "Klassenfahrt Bodensee"), from: d(3), to: d(5) },
    ];
    let next_school = tomorrow.kids.iter().any(|k| !k.lessons.is_empty()).then(|| tomorrow.clone());
    DayData { date, weather, kids, events, afternoon, evening: false, spans, next_school, tomorrow: Some(tomorrow), column: vec![], dish: None, tz: chrono_tz::UTC, at: 0, stale_from: vec![] }
}

// -- drawing primitives ----------------------------------------------------------------

struct Inks {
    black: [u8; 3],
    white: [u8; 3],
    yellow: [u8; 3],
    red: [u8; 3],
    blue: [u8; 3],
    green: [u8; 3],
}

impl Inks {
    fn of(t: &Tone) -> Inks {
        let m = &t.measured;
        Inks { black: m[0], white: m[1], yellow: m[2], red: m[3], blue: m[4], green: m[5] }
    }
    fn status(&self, s: Status) -> [u8; 3] {
        match s {
            Status::Normal => self.green,
            Status::Cancelled => self.red,
            Status::Substitution | Status::Changed => self.yellow,
        }
    }
}

pub(crate) struct Pen<'a> {
    pub(crate) img: &'a mut RgbImage,
    regular: FontRef<'static>,
    bold: FontRef<'static>,
}

impl<'a> Pen<'a> {
    pub(crate) fn new(img: &'a mut RgbImage) -> Pen<'a> {
        Pen {
            img,
            regular: FontRef::try_from_slice(REGULAR).expect("Fira Sans Regular"),
            bold: FontRef::try_from_slice(BOLD).expect("Fira Sans Bold"),
        }
    }

    fn glyphs(&self, bold: bool, size: f32, text: &str) -> (Vec<Glyph>, f32) {
        let font = if bold { &self.bold } else { &self.regular };
        let scaled = font.as_scaled(PxScale::from(size));
        let mut x = 0.0;
        let mut prev = None;
        let mut out = Vec::with_capacity(text.len());
        for ch in text.chars() {
            let id = font.glyph_id(ch);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            out.push(id.with_scale_and_position(size, point(x, 0.0)));
            x += scaled.h_advance(id);
            prev = Some(id);
        }
        (out, x)
    }

    pub(crate) fn width(&self, bold: bool, size: f32, text: &str) -> f32 {
        self.glyphs(bold, size, text).1
    }

    /// Draws `text` with its baseline at `y`; returns the width.
    pub(crate) fn text(&mut self, bold: bool, size: f32, x: f32, y: f32, color: [u8; 3], text: &str) -> f32 {
        let (glyphs, w) = self.glyphs(bold, size, text);
        let font = if bold { self.bold.clone() } else { self.regular.clone() };
        let (iw, ih) = self.img.dimensions();
        for mut g in glyphs {
            g.position.x += x;
            g.position.y += y;
            if let Some(og) = font.outline_glyph(g) {
                let b = og.px_bounds();
                og.draw(|gx, gy, c| {
                    if c > 0.45 {
                        let px = b.min.x as i32 + gx as i32;
                        let py = b.min.y as i32 + gy as i32;
                        if px >= 0 && py >= 0 && (px as u32) < iw && (py as u32) < ih {
                            self.img.put_pixel(px as u32, py as u32, Rgb(color));
                        }
                    }
                });
            }
        }
        w
    }

    /// Text that must fit into `max_w`: shrinks the size until it does (not below 60 %).
    pub(crate) fn text_fit(&mut self, bold: bool, size: f32, x: f32, y: f32, max_w: f32, color: [u8; 3], text: &str) -> f32 {
        let mut s = size;
        while s > size * 0.6 && self.width(bold, s, text) > max_w {
            s -= 2.0;
        }
        self.text(bold, s, x, y, color, text)
    }

    /// Breaks `text` into at most `max_lines` lines of `max_w` at this size, by words; the last
    /// line ends in "…" when the rest does not fit.
    pub(crate) fn wrap(&self, bold: bool, size: f32, text: &str, max_w: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut rest = false;
        for (i, word) in words.iter().enumerate() {
            let try_line = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if cur.is_empty() || self.width(bold, size, &try_line) <= max_w {
                cur = try_line;
            } else if lines.len() + 1 < max_lines {
                lines.push(std::mem::replace(&mut cur, word.to_string()));
            } else {
                rest = i < words.len();
                break;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        if let Some(last) = lines.last_mut() {
            if rest || self.width(bold, size, last) > max_w {
                while !last.is_empty() && self.width(bold, size, &format!("{last} …")) > max_w {
                    last.pop();
                }
                *last = format!("{} …", last.trim_end());
            }
        }
        lines
    }

    /// A note beside a coloured bar: wrapped text from `x`; returns the height used
    /// (36 px for one line, 30 more for each further one).
    fn note(&mut self, x: f32, y: f32, color: [u8; 3], black: [u8; 3], lines: &[String]) -> f32 {
        let n = lines.len().max(1) as f32;
        self.rect(x as i32, (y - 6.0) as i32, 8, (28.0 + 30.0 * (n - 1.0)) as i32, color);
        for (i, l) in lines.iter().enumerate() {
            self.text(false, 26.0, x + 20.0, y + 18.0 + 30.0 * i as f32, black, l);
        }
        6.0 + 30.0 * n
    }

    pub(crate) fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 3]) {
        self.round_rect(x, y, w, h, 0, color);
    }

    fn round_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, color: [u8; 3]) {
        let (iw, ih) = self.img.dimensions();
        for py in y.max(0)..(y + h).min(ih as i32) {
            for px in x.max(0)..(x + w).min(iw as i32) {
                if r > 0 {
                    let cx = px.clamp(x + r, x + w - 1 - r);
                    let cy = py.clamp(y + r, y + h - 1 - r);
                    let (dx, dy) = (px - cx, py - cy);
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                }
                self.img.put_pixel(px as u32, py as u32, Rgb(color));
            }
        }
    }

    fn circle(&mut self, cx: i32, cy: i32, r: i32, color: [u8; 3]) {
        self.round_rect(cx - r, cy - r, 2 * r + 1, 2 * r + 1, r, color);
    }

    fn ring(&mut self, cx: i32, cy: i32, r: i32, stroke: i32, color: [u8; 3], inside: [u8; 3]) {
        self.circle(cx, cy, r, color);
        self.circle(cx, cy, r - stroke, inside);
    }

    /// A weather symbol about `s` px tall, top-left at (x, y).
    fn sky(&mut self, sky: Sky, x: i32, y: i32, s: i32, ink: &Inks) {
        let (cx, cy) = (x + s / 2, y + s / 2);
        match sky {
            Sky::Sun => self.sun(cx, cy, s, ink),
            Sky::SunCloud => {
                // a small sun top right, the cloud in front of it bottom left
                self.sun(cx + s / 5, cy - s / 5, s * 3 / 5, ink);
                self.cloud(cx - s / 10, cy + s / 8, s * 4 / 5, ink);
            }
            Sky::Moon => self.moon(cx, cy, s, ink),
            Sky::MoonCloud => {
                self.moon(cx + s / 5, cy - s / 5, s * 3 / 5, ink);
                self.cloud(cx - s / 10, cy + s / 8, s * 4 / 5, ink);
            }
            Sky::Cloud => self.cloud(cx, cy, s, ink),
            Sky::Rain | Sky::Snow => {
                let st = (s / 14).max(2);
                let cy2 = cy - s / 8;
                self.cloud(cx, cy2, s, ink);
                for i in -1..=1 {
                    let rx = cx as f32 + i as f32 * s as f32 * 0.18;
                    let ry = (cy2 + s * 3 / 10 + st) as f32;
                    if sky == Sky::Rain {
                        self.line(rx + s as f32 * 0.03, ry, rx - s as f32 * 0.03, ry + s as f32 * 0.17, st, ink.blue);
                    } else {
                        let r = (s / 12).max(2);
                        self.ring(rx as i32, (ry + s as f32 * 0.1) as i32, r, (r / 2).max(1), ink.black, ink.white);
                    }
                }
            }
        }
    }

    /// A sun with eight rays, centred at (cx, cy), about `s` px across.
    fn sun(&mut self, cx: i32, cy: i32, s: i32, ink: &Inks) {
        let r = s * 3 / 10;
        let st = (s / 14).max(2);
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let (dx, dy) = (a.cos(), a.sin());
            let (x0, y0) = (cx as f32 + dx * (r as f32 + s as f32 * 0.08), cy as f32 + dy * (r as f32 + s as f32 * 0.08));
            let (x1, y1) = (cx as f32 + dx * (s as f32 * 0.48), cy as f32 + dy * (s as f32 * 0.48));
            self.line(x0, y0, x1, y1, st, ink.black);
        }
        self.ring(cx, cy, r, st, ink.black, ink.yellow);
    }

    /// A dustbin with its lid and two ribs, `s` px tall from (x, y), three quarters as wide.
    fn bin(&mut self, x: i32, y: i32, s: i32, ink: &Inks) {
        let w = s * 3 / 4;
        let st = (s / 12).max(2);
        let top = y + s / 6;
        self.rect(x + w / 2 - s / 8, y + s / 12, s / 4, st, ink.black);
        self.rect(x, top, w, st, ink.black);
        self.rect(x + st, top + st, w - 2 * st, s - s / 6 - st, ink.black);
        self.rect(x + 2 * st, top + 2 * st, w - 4 * st, s - s / 6 - 3 * st, ink.white);
        for k in 1..=2 {
            self.rect(x + k * w / 3, top + 3 * st, st, s - s / 6 - 5 * st, ink.black);
        }
    }

    /// A suitcase with handle and two straps, `s` px wide from (x, y), black outline like the other icons.
    fn suitcase(&mut self, x: i32, y: i32, s: i32, ink: &Inks) {
        let st = (s / 12).max(2);
        let h = s * 3 / 4;
        let top = y + s / 5;
        // handle: a small black arch with a white hole
        self.round_rect(x + s / 3, y, s / 3, s / 4, st, ink.black);
        self.rect(x + s / 3 + st, y + st, s / 3 - 2 * st, s / 4, ink.white);
        self.round_rect(x, top, s, h, s / 8, ink.black);
        self.round_rect(x + st, top + st, s - 2 * st, h - 2 * st, s / 10, ink.white);
        for k in [s / 4, s * 3 / 4 - st] {
            self.rect(x + k, top + st, st, h - 2 * st, ink.black);
        }
    }

    /// A crescent moon, centred at (cx, cy), about `s` px across.
    fn moon(&mut self, cx: i32, cy: i32, s: i32, ink: &Inks) {
        let r = s * 2 / 5;
        self.circle(cx, cy, r, ink.black);
        self.circle(cx + r / 2, cy - r / 3, r - 1, ink.white);
    }

    /// A cloud outline (white inside), centred at (cx, cy2), about `s` px across.
    fn cloud(&mut self, cx: i32, cy2: i32, s: i32, ink: &Inks) {
        let st = (s / 14).max(2);
        let parts = [(cx - s / 4, cy2 + s / 10, s / 5), (cx, cy2 - s / 10, s / 4), (cx + s / 4, cy2 + s / 10, s / 5)];
        for (px, py, r) in parts {
            self.circle(px, py, r, ink.black);
        }
        self.rect(cx - s / 4, cy2 + s / 10 - s / 5, s / 2, s * 2 / 5, ink.black);
        for (px, py, r) in parts {
            self.circle(px, py, r - st, ink.white);
        }
        self.rect(cx - s / 4, cy2 + s / 10 - s / 5 + st, s / 2, s * 2 / 5 - 2 * st, ink.white);
    }

    /// The hourly strip: for each entry the hour on top, the symbol, the temperature below.
    /// Centred in `w`; about 110 px tall from `y`.
    fn hours(&mut self, hours: &[HourCast], x: f32, y: f32, w: f32, ink: &Inks) {
        if hours.is_empty() {
            return;
        }
        let col = w / hours.len() as f32;
        let icon = (col * 0.5).min(40.0) as i32;
        for (i, h) in hours.iter().enumerate() {
            let cx = x + col * (i as f32 + 0.5);
            let hour = h.hour;
            let label = trh!("{hour}:00", "{hour} Uhr");
            let lw = self.width(false, 20.0, &label);
            self.text(false, 20.0, cx - lw / 2.0, y + 18.0, ink.black, &label);
            self.sky(h.sky, (cx - icon as f32 / 2.0) as i32, (y + 26.0) as i32, icon, ink);
            let t = format!("{}°", h.temp);
            let tw = self.width(true, 26.0, &t);
            self.text(true, 26.0, cx - tw / 2.0, y + 26.0 + icon as f32 + 26.0, ink.black, &t);
        }
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: i32, color: [u8; 3]) {
        let n = ((x1 - x0).abs().max((y1 - y0).abs()) as i32).max(1);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let (px, py) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
            self.circle(px.round() as i32, py.round() as i32, w / 2, color);
        }
    }
}

// -- pieces -------------------------------------------------------------------------

/// The periods as blocks: green normal, red cancelled, yellow substitution or change.
/// `slots`: how many blocks the width is divided into (at least six), the same for every row
/// of a tile so the periods stand in columns.
fn lesson_row(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, lessons: &[Lesson], h: f32, slots: usize) {
    if lessons.is_empty() {
        return;
    }
    let gap = h * 0.12;
    let bw = ((w + gap) / lessons.len().max(slots).max(6) as f32 - gap).min(h * 1.9);
    let size = (h * 0.5).min(bw * 0.55);
    for (i, l) in lessons.iter().enumerate() {
        let bx = x + i as f32 * (bw + gap);
        let c = ink.status(l.status);
        pen.round_rect(bx as i32, y as i32, bw as i32, h as i32, (h * 0.12) as i32, c);
        let fg = if l.status == Status::Normal || l.status == Status::Cancelled { ink.white } else { ink.black };
        // the abbreviation must stay inside its block: smaller, then cut short
        let room = bw - 4.0;
        let mut s = size;
        let mut subj = l.subject.clone();
        while s > size * 0.65 && pen.width(true, s, &subj) > room {
            s -= 1.0;
        }
        while subj.chars().count() > 2 && pen.width(true, s, &subj) > room {
            subj.pop();
        }
        let tw = pen.width(true, s, &subj);
        pen.text(true, s, bx + (bw - tw) / 2.0, y + h * 0.68, fg, &subj);
        if l.status == Status::Cancelled {
            pen.rect((bx + bw * 0.15) as i32, (y + h * 0.5 - h * 0.04) as i32, (bw * 0.7) as i32, (h * 0.08) as i32, ink.white);
        }
    }
}

/// The photo: path and the crop to use (None = centred).
pub struct PhotoIn<'a> {
    pub path: &'a Path,
    pub crop: Option<Crop>,
    /// A webcam's name and time, on a small plate bottom left of the photo.
    pub caption: Option<String>,
}

/// A small white plate with one line of text, its bottom left corner at (x, bottom).
fn caption_plate(pen: &mut Pen, ink: &Inks, x: f32, bottom: f32, max_w: f32, text: &str) {
    let w = (pen.width(false, 26.0, text) + 32.0).min(max_w);
    pen.round_rect(x as i32, (bottom - 46.0) as i32, w as i32, 46, 12, ink.white);
    pen.text_fit(false, 26.0, x + 16.0, bottom - 14.0, w - 32.0, ink.black, text);
}

/// A photo alone with only a caption (a webcam when no weather is set up).
pub fn render_captioned(path: &Path, crop: Option<Crop>, fit: &str, caption: &str, disp: &Display, t: &Tone) -> Result<Rendered> {
    let mut canvas = render::photo_canvas(path, crop, fit, disp, t)?;
    let ink = Inks::of(t);
    {
        let (tw, th) = (canvas.width() as f32, canvas.height() as f32);
        let mut pen = Pen::new(&mut canvas);
        caption_plate(&mut pen, &ink, 36.0, th - 36.0, tw * 0.6, caption);
    }
    let idx = render::quantize(&canvas, &t.measured, t.dither != "none");
    render::finish(&idx, disp, t)
}

/// A portrait cutout trimmed to the room above the strip: what has to go comes two thirds off
/// the bottom and one third off the top, so heads in the upper part stay.
fn upper_trim(crop: Option<Crop>, w: u32, h: u32, tw: u32, th: u32) -> Crop {
    let c = crop.unwrap_or(Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
    let mut t = render::fix_aspect(c, w, h, tw, th);
    let excess = c.h.min(1.0) - t.h;
    if excess > 0.0 {
        t.y = (c.y + excess / 3.0).clamp(0.0, 1.0 - t.h);
    }
    t
}

/// The photo beside the column of tiles, or above the strip.
pub fn render(layout: Layout, d: &DayData, photo: &PhotoIn, disp: &Display, t: &Tone) -> Result<Rendered> {
    let (tw, th) = disp.logical_size();
    anyhow::ensure!((tw > th) == (layout == Layout::Quarter), "the column needs a landscape panel, the strip a portrait one");
    let ink = Inks::of(t);
    let mut canvas = RgbImage::from_pixel(tw, th, Rgb(ink.white));
    let bg = if disp.background == "black" { [0, 0, 0] } else { [255, 255, 255] };
    let rect = layout.photo_rect();
    let img = render::open_photo(photo.path)?;
    let crop = if layout == Layout::Strip { Some(upper_trim(photo.crop, img.width(), img.height(), rect.2, rect.3)) } else { photo.crop };
    let mut part = render::compose(&img, rect.2, rect.3, "crop", crop, bg);
    render::apply_tone(&mut part, t);
    render::into_ink_range(&mut part, &t.measured);
    imageops::replace(&mut canvas, &part, rect.0 as i64, rect.1 as i64);
    let info = layout.info_rect();
    {
        let mut pen = Pen::new(&mut canvas);
        pen.rect(info.0 as i32, info.1 as i32, info.2 as i32, info.3 as i32, ink.white);
        // a hairline between photo and information
        let (hx, hy, hw, hh) = layout.hairline();
        pen.rect(hx, hy, hw, hh, ink.black);
        if let Some(c) = &photo.caption {
            caption_plate(&mut pen, &ink, rect.0 as f32 + 36.0, (rect.1 + rect.3) as f32 - 36.0, rect.2 as f32 * 0.6, c);
        }
        draw_quarter(&mut pen, &ink, d, &layout.columns());
    }
    let idx = render::quantize(&canvas, &t.measured, t.dither != "none");
    render::finish(&idx, disp, t)
}

/// The photo alone, the weather in a small box in its top right corner: for days with
/// nothing else to tell. Works on either mount.
pub fn render_overlay(w: &Weather, path: &Path, crop: Option<Crop>, fit: &str, caption: Option<&str>, disp: &Display, t: &Tone) -> Result<Rendered> {
    let mut canvas = render::photo_canvas(path, crop, fit, disp, t)?;
    let ink = Inks::of(t);
    {
        let tw = canvas.width() as f32;
        let canvas_h = canvas.height() as f32;
        let mut pen = Pen::new(&mut canvas);
        let ww = w.waste.as_ref().map(|t| pen.width(false, 26.0, &t.text()) + 96.0).unwrap_or(0.0);
        let trip_ski = w.trips.iter().flat_map(|t| t.ski.iter());
        let sw = w.ski.iter().chain(trip_ski).map(|(_, l)| pen.width(false, 24.0, l) + 100.0).fold(0.0_f32, f32::max);
        let trw = w
            .trips
            .iter()
            .map(|t| {
                let head = pen.width(true, 28.0, &t.title) + pen.width(true, 28.0, &t.when) + 120.0;
                let line = t.weather.as_ref().map(|(_, l)| pen.width(false, 26.0, l) + 100.0).unwrap_or(0.0);
                let todo = t.todo.iter().map(|l| pen.width(true, 26.0, l) + 100.0).fold(0.0_f32, f32::max);
                head.max(line).max(todo)
            })
            .fold(0.0_f32, f32::max);
        let lw = (pen.width(false, 28.0, &w.line) + 48.0).max(ww).max(sw).max(trw);
        let bw = lw.max(if w.hours.is_empty() { 300.0 } else { 480.0 }).min(tw * 0.45);
        let bh = 150.0 + weather_extra(w);
        let (ix, iy, iw) = tile(&mut pen, &ink, tw - 36.0 - bw, 36.0, bw, bh);
        let lw = pen.text(true, 50.0, ix, iy + 48.0, ink.black, &trh!("Today", "Heute"));
        weather_body(&mut pen, &ink, w, ix, iy, iw, lw);
        if let Some(c) = caption {
            caption_plate(&mut pen, &ink, 36.0, canvas_h - 36.0, tw * 0.5, c);
        }
    }
    let idx = render::quantize(&canvas, &t.measured, t.dither != "none");
    render::finish(&idx, disp, t)
}

/// Height of the small battery, and the width of its icon with the tip.
const BATTERY_H: f32 = 18.0;
const BATTERY_ICON: f32 = 36.0;

fn battery_width(pen: &Pen, b: Battery) -> f32 {
    let label = b.label();
    BATTERY_ICON + if label.is_empty() { 0.0 } else { 6.0 + pen.width(false, 22.0, &label) }
}

/// A small battery: an icon and the days left ("15 d"), right-aligned at `right`, `BATTERY_H`
/// high from `top`. Red from five days down, a bolt while charging.
fn battery(pen: &mut Pen, ink: &Inks, right: f32, top: f32, b: Battery) {
    let (bw, bh) = (BATTERY_ICON as i32 - 4, BATTERY_H as i32);
    let x = (right - battery_width(pen, b)) as i32;
    let y = top as i32;
    let color = if b.low() { ink.red } else { ink.black };
    pen.round_rect(x, y, bw, bh, 4, ink.black);
    pen.round_rect(x + 2, y + 2, bw - 4, bh - 4, 2, ink.white);
    pen.rect(x + bw, y + 5, 4, bh - 10, ink.black);
    if b.charging {
        let (cx, cy) = ((x + bw / 2) as f32, (y + bh / 2) as f32);
        pen.line(cx + 3.0, cy - 5.0, cx - 4.0, cy, 2, ink.black);
        pen.line(cx - 4.0, cy, cx + 4.0, cy, 2, ink.black);
        pen.line(cx + 4.0, cy, cx - 3.0, cy + 5.0, 2, ink.black);
        return;
    }
    let inner = bw - 8;
    let w = (inner as f32 * b.pct as f32 / 100.0).round().max(if b.pct > 0 { 3.0 } else { 0.0 }) as i32;
    pen.rect(x + 4, y + 4, w, bh - 8, color);
    pen.text(false, 22.0, x as f32 + BATTERY_ICON + 6.0, top + 16.0, color, &b.label());
}

// -- the quarter: a narrow column of tiles ---------------------------------------------

/// A white tile with a thin black border; returns the inner x, y, width.
fn tile(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32) {
    pen.round_rect(x as i32, y as i32, w as i32, h as i32, 18, ink.black);
    pen.round_rect(x as i32 + 3, y as i32 + 3, w as i32 - 6, h as i32 - 6, 15, ink.white);
    (x + 24.0, y + 24.0, w - 48.0)
}

/// Height of a tile's title line from the inner top; without a title the first line starts
/// a little higher (`NO_TITLE_H`).
const TITLE_H: f32 = 50.0;
const NO_TITLE_H: f32 = -8.0;

fn tile_title(pen: &mut Pen, ink: &Inks, x: f32, y: f32, title: &str) -> f32 {
    pen.text(true, 32.0, x, y + 30.0, ink.black, title);
    y + TITLE_H
}

/// A title when there is one, else nothing: the tiles show what they are without one.
fn tile_head(pen: &mut Pen, ink: &Inks, x: f32, y: f32, title: Option<&str>) -> f32 {
    match title {
        Some(t) => tile_title(pen, ink, x, y, t),
        None => y + NO_TITLE_H,
    }
}

fn head_h(title: Option<&str>) -> f32 {
    if title.is_some() { TITLE_H } else { NO_TITLE_H }
}

/// One line with a coloured bar: "Mia · 3. Stunde entfällt".
fn marked_line(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, color: [u8; 3], bold: &str, text: &str) -> f32 {
    pen.rect(x as i32, (y + 6.0) as i32, 8, 34, color);
    let bw = if bold.is_empty() { 0.0 } else { pen.text(true, 28.0, x + 22.0, y + 34.0, ink.black, bold) + 12.0 };
    pen.text_fit(false, 28.0, x + 22.0 + bw, y + 34.0, w - 22.0 - bw, ink.black, text);
    y + 44.0
}

/// What the weather adds below its first 150 px: the hours strip, the sun and bins line,
/// the second place's line.
/// Height of the hours strip under the weather, rule included.
const HOURS_H: f32 = 104.0;

fn weather_extra(w: &Weather) -> f32 {
    (if w.hours.is_empty() { 0.0 } else { HOURS_H })
        + (if w.waste.is_some() { 52.0 } else { 0.0 })
        + (if w.away.is_some() { 52.0 } else { 0.0 })
        + 80.0 * w.ski.len() as f32
        + w.trips.iter().map(trip_extra).sum::<f32>()
}

/// Temperature and symbol at the right of the first line, the sunrise and sunset as a small
/// stack left of them when there is room (`left` is the width of the caller's title at the
/// line's left), the text line, then the hours strip and the second place, each under a rule.
fn weather_body(pen: &mut Pen, ink: &Inks, w: &Weather, ix: f32, iy: f32, iw: f32, left: f32) {
    let t = format!("{}°", w.temp);
    let tw = pen.width(true, 44.0, &t);
    pen.text(true, 44.0, ix + iw - tw, iy + 46.0, ink.black, &t);
    // the frame's battery in the tile's corner, above the temperature
    let mut right = tw;
    if let Some(b) = w.battery {
        right = right.max(battery_width(pen, b));
        battery(pen, ink, ix + iw, iy - 12.0, b);
    }
    let sky_x = ix + iw - right - 78.0;
    pen.sky(w.sky, sky_x as i32, (iy - 6.0) as i32, 68, ink);
    // the day's light, tucked between the title and the symbol: a small sun, the times stacked
    if let Some((up, down)) = &w.sun {
        let sw = pen.width(false, 24.0, up).max(pen.width(false, 24.0, down));
        let x = sky_x - 16.0 - sw;
        if x - 34.0 >= ix + left + 16.0 {
            pen.sun((x - 20.0) as i32, (iy + 26.0) as i32, 26, ink);
            pen.text(false, 24.0, x, iy + 24.0, ink.black, up);
            pen.text(false, 24.0, x, iy + 50.0, ink.black, down);
        }
    }
    pen.text_fit(false, 28.0, ix, iy + 100.0, iw, ink.black, &w.line);
    let mut y = iy + 116.0;
    if !w.hours.is_empty() {
        pen.rect(ix as i32, y as i32, iw as i32, 2, ink.black);
        pen.hours(&w.hours, ix, y + 6.0, iw, ink);
        y += HOURS_H;
    }
    // the bins: "Morgen: Restmüll · Wertstoff Mo 5.1.", today's or tomorrow's in bold
    if let Some(t) = &w.waste {
        pen.rect(ix as i32, y as i32, iw as i32, 2, ink.black);
        pen.bin((ix + 4.0) as i32, (y + 10.0) as i32, 36, ink);
        let mut x = ix + 48.0;
        if !t.soon.is_empty() {
            x += pen.text(true, 26.0, x, y + 38.0, ink.black, &t.soon);
        }
        if !t.rest.is_empty() {
            let r = if t.soon.is_empty() { t.rest.clone() } else { format!(" · {}", t.rest) };
            pen.text_fit(false, 26.0, x, y + 38.0, ix + iw - x, ink.black, &r);
        }
        y += 52.0;
    }
    if let Some(a) = &w.away {
        pen.rect(ix as i32, y as i32, iw as i32, 2, ink.black);
        pen.sky(a.sky, ix as i32, (y + 8.0) as i32, 40, ink);
        let pw = pen.text(true, 28.0, ix + 52.0, y + 40.0, ink.black, &a.place) + 12.0;
        pen.text_fit(false, 28.0, ix + 52.0 + pw, y + 40.0, iw - 52.0 - pw, ink.black, &format!("{}° {}", a.temp, a.line));
        y += 52.0;
    }
    // the ski resorts: name, then the snow under it
    for (name, line) in &w.ski {
        y = ski_row(pen, ink, ix, y, iw, name, line);
    }
    // the holidays: suitcase, name, countdown; due reminders; the weather there; its resorts
    for t in &w.trips {
        pen.rect(ix as i32, y as i32, iw as i32, 2, ink.black);
        pen.suitcase(ix as i32, (y + 10.0) as i32, 40, ink);
        let cw = pen.width(true, 28.0, &t.when);
        pen.text(true, 28.0, ix + iw - cw, y + 40.0, ink.blue, &t.when);
        pen.text_fit(true, 28.0, ix + 52.0, y + 40.0, iw - 52.0 - cw - 16.0, ink.black, &t.title);
        y += 52.0;
        // due reminders: an empty red box, the text beside it
        for line in &t.todo {
            pen.rect((ix + 8.0) as i32, (y + 2.0) as i32, 26, 26, ink.red);
            pen.rect((ix + 12.0) as i32, (y + 6.0) as i32, 18, 18, ink.white);
            pen.text_fit(true, 26.0, ix + 52.0, y + 26.0, iw - 52.0, ink.black, line);
            y += 40.0;
        }
        if let Some((sky, line)) = &t.weather {
            pen.sky(*sky, (ix + 4.0) as i32, (y - 4.0) as i32, 34, ink);
            pen.text_fit(false, 26.0, ix + 52.0, y + 26.0, iw - 52.0, ink.black, line);
            y += 40.0;
        }
        for (name, line) in &t.ski {
            y = ski_row(pen, ink, ix, y, iw, name, line);
        }
    }
}

/// One ski resort under a rule: name, then the snow under it. Returns the y below it.
fn ski_row(pen: &mut Pen, ink: &Inks, ix: f32, y: f32, iw: f32, name: &str, line: &str) -> f32 {
    pen.rect(ix as i32, y as i32, iw as i32, 2, ink.black);
    pen.sky(Sky::Snow, ix as i32, (y + 10.0) as i32, 40, ink);
    pen.text_fit(true, 28.0, ix + 52.0, y + 38.0, iw - 52.0, ink.black, name);
    pen.text_fit(false, 24.0, ix + 52.0, y + 68.0, iw - 52.0, ink.black, line);
    y + 80.0
}

/// The height the holiday adds to the weather.
fn trip_extra(t: &TripView) -> f32 {
    52.0 + (if t.weather.is_some() { 40.0 } else { 0.0 }) + 40.0 * t.todo.len() as f32 + 80.0 * t.ski.len() as f32
}

/// The timetable tile: per child the name, the periods as coloured blocks (green as always,
/// red cancelled, yellow substitution or other change) and, when something is different,
/// the one line that says what. `weather` adds the day's weather under the title (tomorrow).
/// Returns the y below the tile.
/// Each child's name stands as a small heading above its rows, so the lesson blocks get the
/// whole width (seven or eight periods, long names). Height of that heading line.
const NAME_H: f32 = 32.0;

/// How tightly the column is packed. `draw_quarter` tries these in order and keeps the first
/// that leaves the calendar a line for each of its sections; no tile is left out.
#[derive(Clone, Copy, Debug)]
struct Dense {
    /// Space between the tiles.
    gap: f32,
    /// Lines a timetable note may wrap to.
    note_lines: usize,
    /// Height of the lesson blocks, as a share of the full size.
    block: f32,
    /// The next hours under the weather.
    hours: bool,
    /// The holidays in the weather tile: 2 with weather and snow there, 1 the countdowns and
    /// the due reminders, 0 none.
    trip: u8,
}

const DENSE: [Dense; 4] = [
    Dense { gap: 24.0, note_lines: 2, block: 1.0, hours: true, trip: 2 },
    Dense { gap: 16.0, note_lines: 1, block: 1.0, hours: true, trip: 1 },
    Dense { gap: 12.0, note_lines: 1, block: 0.82, hours: true, trip: 0 },
    Dense { gap: 12.0, note_lines: 1, block: 0.82, hours: false, trip: 0 },
];

fn timetable_tile(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, title: Option<&str>, d: &DayData, dn: Dense) -> f32 {
    let bh = 52.0 * dn.block;
    let school = d.kids.iter().any(|k| !k.lessons.is_empty());
    let rows: Vec<&Kid> = if school { d.kids.iter().collect() } else { vec![] };
    // one grid for all children: period 3 stands under period 3
    let slots = rows.iter().map(|k| k.lessons.len()).max().unwrap_or(0);
    // notes wrap instead of running into the edge
    let notes: Vec<Option<(Status, Vec<String>)>> = rows
        .iter()
        .map(|k| k.note.as_ref().filter(|(s, _)| *s != Status::Normal).map(|(s, n)| (*s, pen.wrap(false, 26.0, n, w - 48.0 - 20.0, dn.note_lines))))
        .collect();
    let note_h = |n: &Option<(Status, Vec<String>)>| n.as_ref().map_or(0.0, |(_, l)| 6.0 + 30.0 * l.len() as f32);
    let row_h = |i: usize, k: &Kid| -> f32 {
        if k.lessons.is_empty() {
            44.0
        } else {
            NAME_H + bh + 18.0 + note_h(&notes[i])
        }
    };
    let body: f32 = if rows.is_empty() { 44.0 } else { rows.iter().enumerate().map(|(i, k)| row_h(i, k)).sum() };
    let h = head_h(title) + body + 48.0;
    let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
    let mut ty = tile_head(pen, ink, ix, iy, title);
    if rows.is_empty() {
        pen.text(false, 28.0, ix, ty + 34.0, ink.black, &trh!("no school", "schulfrei"));
        return y + h;
    }
    let free = trh!("no school", "frei");
    for (i, k) in rows.into_iter().enumerate() {
        if k.lessons.is_empty() {
            // this child only: no school, or no data
            let nw2 = pen.text(true, 28.0, ix, ty + 34.0, ink.black, &k.name) + 12.0;
            let what = k.note.as_ref().map(|(_, n)| n.as_str()).unwrap_or(&free);
            pen.text_fit(false, 28.0, ix + nw2, ty + 34.0, iw - nw2, ink.black, what);
            ty += 44.0;
            continue;
        }
        pen.text_fit(true, 26.0, ix, ty + 25.0, iw, ink.black, &k.name);
        ty += NAME_H;
        lesson_row(pen, ink, ix, ty + 4.0, iw, &k.lessons, bh, slots);
        ty += bh + 18.0;
        if let Some((st, lines)) = &notes[i] {
            ty += pen.note(ix, ty, ink.status(*st), ink.black, lines);
        }
    }
    y + h
}

/// One line of the calendar tile: coloured bar, bold part, text.
struct Line([u8; 3], String, String);

/// Rows of the calendar tile.
const LINE_H: f32 = 44.0;
const HEAD_H: f32 = 40.0;
/// A tile's title and bottom margin.
const TILE_FRAME: f32 = NO_TITLE_H + 36.0;

/// The calendar tile: sections ("Heute", "Morgen, Mo 21.12.", "Die nächsten Tage"), each with
/// its lines. When the space is short every section keeps at least one line and the rest is
/// shared out in order (sections named in `drop` go first when not even that fits); a cut
/// section ends in "… und 2 weitere". Headings only when there is more than one section (the
/// multi-day one always has its heading).
/// Height of the calendar with one line in each of `n` sections (`flagged` of them always
/// carry their heading).
fn cal_min_h(n: usize, flagged: usize) -> f32 {
    TILE_FRAME + n.max(1) as f32 * LINE_H + if n > 1 { n as f32 * HEAD_H } else { flagged.min(1) as f32 * HEAD_H }
}

/// The least a listed calendar gets, also when tiles below it want the room: a heading and a line.
const CAL_MIN: f32 = TILE_FRAME + LINE_H + HEAD_H;

/// Which section of the calendar tile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sec {
    Today,
    Tomorrow,
    /// "Die nächsten Tage": multi-day entries.
    Coming,
}

struct Section {
    kind: Sec,
    title: String,
    lines: Vec<Line>,
}

impl Section {
    /// Tomorrow's and the multi-day ones carry their heading even alone.
    fn always_head(&self) -> bool {
        self.kind != Sec::Today
    }
}

fn sections_tile(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, sections: Vec<Section>, drop: &[Sec], max_h: f32) -> f32 {
    let mut sections: Vec<Section> = sections.into_iter().filter(|s| !s.lines.is_empty()).collect();
    // too little room for a line of each: sections go in the order of `drop`
    let min_h = |v: &[Section]| cal_min_h(v.len(), v.iter().filter(|s| s.always_head()).count());
    for kind in drop {
        if sections.len() <= 1 || min_h(&sections) <= max_h {
            break;
        }
        sections.retain(|s| s.kind != *kind);
    }
    // only tomorrow's left: say so in the title
    let many = sections.len() > 1;
    let head = |s: &Section| many || s.always_head();
    let heads = sections.iter().filter(|s| head(s)).count() as f32;
    let total: usize = sections.iter().map(|s| s.lines.len()).sum();
    let budget = (((max_h - TILE_FRAME - heads * HEAD_H) / LINE_H).floor().max(sections.len() as f32)) as usize;
    // lines per section: all if they fit, else at least one each, the rest in order
    let mut take: Vec<usize> = sections.iter().map(|s| s.lines.len().min(1)).collect();
    if total <= budget {
        take = sections.iter().map(|s| s.lines.len()).collect();
    } else {
        let mut left = budget.saturating_sub(take.iter().sum());
        while left > 0 {
            let before = left;
            for (i, s) in sections.iter().enumerate() {
                if left > 0 && take[i] < s.lines.len() {
                    take[i] += 1;
                    left -= 1;
                }
            }
            if left == before {
                break;
            }
        }
    }
    let rows = if sections.is_empty() { 1.0 } else { take.iter().sum::<usize>() as f32 };
    let h = TILE_FRAME + heads * HEAD_H + rows * LINE_H;
    // not even one line fits: leave the tile out rather than run over the edge
    if h > max_h {
        return y;
    }
    let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
    let mut ty = iy + NO_TITLE_H;
    if sections.is_empty() {
        pen.text(false, 28.0, ix, ty + 34.0, ink.black, &trh!("no appointments", "keine Termine"));
    }
    for (i, s) in sections.iter().enumerate() {
        if head(s) {
            pen.text(true, 26.0, ix, ty + 30.0, ink.blue, &s.title);
            ty += HEAD_H;
        }
        let n = take[i];
        for (j, Line(c, b, t)) in s.lines.iter().take(n).enumerate() {
            if j + 1 == n && n < s.lines.len() && n >= 2 {
                let more = s.lines.len() - n + 1;
                pen.text_fit(false, 28.0, ix, ty + 34.0, iw, ink.black, &trh!("… and {more} more", "… und {more} weitere"));
                ty += LINE_H;
            } else {
                ty = marked_line(pen, ink, ix, ty, iw, *c, b, t);
            }
        }
    }
    y + h
}

fn timetable_two(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, today: &DayData, next: &DayData, dn: Dense) -> f32 {
    // block height and line pitch of the two rows
    let (bh, rs) = (36.0 * dn.block, 44.0 * dn.block);
    let tomorrow = next.date == today.date + chrono::Duration::days(1);
    let (today_label, tomorrow_label) = (trh!("today", "heute"), trh!("tomorrow", "morgen"));
    let next_label = if tomorrow { tomorrow_label.clone() } else { weekday_short(next.date, i18n::household()).to_string() };
    let note = |k: &Kid| k.note.as_ref().filter(|(s, _)| *s != Status::Normal).cloned();
    // pair the children by name: both days come from the same list
    let rows: Vec<(&Kid, Option<&Kid>)> = today.kids.iter().map(|k| (k, next.kids.iter().find(|n| n.name == k.name))).collect();
    // one grid for both days and all children: period 3 today stands over period 3 tomorrow
    let slots = rows.iter().flat_map(|(t, n)| [t.lessons.len(), n.map_or(0, |n| n.lessons.len())]).max().unwrap_or(0);
    let lw = [&today_label, &tomorrow_label, &next_label].iter().map(|l| pen.width(false, 24.0, l)).fold(0.0_f32, f32::max) + 12.0;
    // notes wrap (up to two lines) instead of running into the edge
    let notes: Vec<Option<(Status, Vec<String>)>> =
        rows.iter().map(|(_, n)| n.and_then(note).map(|(s, t)| (s, pen.wrap(false, 26.0, &t, w - 48.0 - lw - 20.0, dn.note_lines)))).collect();
    let row_h = |i: usize, (t, n): &(&Kid, Option<&Kid>)| -> f32 {
        let nl = n.map(|n| !n.lessons.is_empty()).unwrap_or(false);
        if t.lessons.is_empty() && !nl {
            44.0
        } else {
            NAME_H + 2.0 * rs + 8.0 + notes[i].as_ref().map_or(0.0, |(_, l)| 6.0 + 30.0 * l.len() as f32)
        }
    };
    let h = NO_TITLE_H + rows.iter().enumerate().map(|(i, r)| row_h(i, r)).sum::<f32>() + 36.0;
    let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
    let mut ty = iy + NO_TITLE_H;
    let free = trh!("no school", "frei");
    for (i, r) in rows.iter().enumerate() {
        let (t, n) = r;
        let nl = n.map(|n| !n.lessons.is_empty()).unwrap_or(false);
        if t.lessons.is_empty() && !nl {
            let nw2 = pen.text(true, 28.0, ix, ty + 34.0, ink.black, &t.name) + 12.0;
            pen.text_fit(false, 28.0, ix + nw2, ty + 34.0, iw - nw2, ink.black, &free);
            ty += 44.0;
            continue;
        }
        pen.text_fit(true, 26.0, ix, ty + 25.0, iw, ink.black, &t.name);
        ty += NAME_H;
        let lx = ix;
        for (i, (label, lessons)) in [(today_label.as_str(), &t.lessons), (next_label.as_str(), &n.map(|n| n.lessons.clone()).unwrap_or_default())].into_iter().enumerate() {
            let ry = ty + i as f32 * rs;
            pen.text(false, 24.0, lx, ry + bh - 4.0, ink.black, label);
            if lessons.is_empty() {
                pen.text(false, 26.0, lx + lw, ry + bh - 4.0, ink.black, &free);
            } else {
                lesson_row(pen, ink, lx + lw, ry + 2.0, iw - lw, lessons, bh, slots);
            }
        }
        ty += 2.0 * rs + 8.0;
        if let Some((st, lines)) = &notes[i] {
            ty += pen.note(lx + lw, ty - 4.0, ink.status(*st), ink.black, lines);
        }
    }
    y + h
}

/// The column's own tiles, in their order: what the column shows unless the household chose
/// its own list (#68).
pub const DEFAULT_COLUMN: [&str; 4] = ["rahmen.weather", "rahmen.timetable", "rahmen.homework", "rahmen.calendar"];

/// The day's recipe: only in the column when the household lists it.
pub const RECIPE: &str = "rahmen.recipe";
/// Its type at each packing of `DENSE`, and what the whole recipe may shrink to beyond that:
/// 16 px are 12 pt on the 32 inch panel, the size of a book.
const RECIPE_TYPE: [f32; DENSE.len()] = [28.0, 26.0, 24.0, 22.0];
use crate::recipes::NAME_ONLY;
const RECIPE_FRAME: f32 = 40.0;
const RECIPE_SMALL: [f32; 5] = [20.0, 19.0, 18.0, 17.0, 16.0];

/// From loose to tight: the first packing where every tile gets its room wins. When even the
/// tightest does not do, tiles go from the bottom of the list up, except the kept ones; when
/// that does not do either, everything kept at the tightest packing. The day's recipe shows
/// its steps only where all of them fit, and shrinks before another tile goes.
fn draw_quarter(pen: &mut Pen, ink: &Inks, d: &DayData, cols: &[(u32, u32, u32, u32)]) {
    let morning = !d.afternoon;
    // tiles with nothing to show in this picture take no place, also not in the strip's rule
    let all: Vec<ColTile> = d.entries().into_iter().filter(|e| shows(d, e)).collect();
    // the recipe's type, where it has room at all with (or without) its steps
    let sizes = |steps: bool| -> Vec<f32> {
        let Some(r) = d.dish.as_ref().filter(|_| all.iter().any(|e| e.key == RECIPE)) else { return vec![] };
        let (w, room) = (cols[0].2 as f32 - 60.0 - 48.0, cols.iter().map(|c| c.3).max().unwrap_or(0) as f32 - 56.0);
        let mut scratch = RgbImage::new(1, 1);
        let pen = Pen::new(&mut scratch);
        RECIPE_TYPE.into_iter().chain(RECIPE_SMALL).filter(|s| crate::recipes::short_form(&pen, r, w, *s, steps, !morning && !steps).height + RECIPE_FRAME <= room).collect()
    };
    let (whole, short) = (if morning { vec![] } else { sizes(true) }, sizes(false));
    // every packing with the recipe's type for it, then its smaller types
    let packings = |recipe: &[f32]| -> Vec<(Dense, f32)> {
        if recipe.is_empty() {
            return DENSE.into_iter().map(|dn| (dn, NAME_ONLY)).collect();
        }
        DENSE.into_iter().zip(RECIPE_TYPE).chain(RECIPE_SMALL.map(|s| (DENSE[DENSE.len() - 1], s))).filter(|(_, s)| recipe.contains(s)).collect()
    };
    let droppable: Vec<usize> = (0..all.len()).rev().filter(|&i| !all[i].keep).collect();
    let without = |gone: &[usize]| -> Vec<&ColTile> { all.iter().enumerate().filter(|(i, _)| !gone.contains(i)).map(|(_, e)| e).collect() };
    let clean = pen.img.clone();
    let fits = |pen: &mut Pen, shown: &[&ColTile], dn: Dense, recipe: (f32, bool)| {
        let ok = quarter_at(pen, ink, d, cols, shown, dn, recipe).wants;
        if !ok {
            *pen.img = clean.clone();
        }
        ok
    };
    let tight = DENSE[DENSE.len() - 1];
    // the whole recipe, if it fits: set smaller than anything else if need be, and in place of
    // tiles below it; those go only when that makes it fit
    if let Some(r) = all.iter().position(|e| e.key == RECIPE).filter(|_| !whole.is_empty()) {
        let below: Vec<usize> = droppable.iter().copied().filter(|&i| i > r).collect();
        for n in 0..=below.len() {
            let shown = without(&below[..n]);
            for (dn, size) in packings(&whole) {
                if fits(pen, &shown, dn, (size, true)) {
                    return;
                }
            }
        }
    }
    for n in 0..=droppable.len() {
        let shown = without(&droppable[..n]);
        for (dn, size) in packings(&short) {
            if fits(pen, &shown, dn, (size, false)) {
                return;
            }
        }
    }
    let kept: Vec<&ColTile> = all.iter().filter(|e| e.keep).collect();
    // the largest type of the recipe that leaves every other kept tile its least, else its name
    for size in short.into_iter().filter(|s| *s <= RECIPE_TYPE[DENSE.len() - 1]) {
        if quarter_at(pen, ink, d, cols, &kept, tight, (size, false)).complete {
            return;
        }
        *pen.img = clean.clone();
    }
    // its name is short: what had to go for the ingredients may have room again
    if all.iter().any(|e| e.key == RECIPE) {
        for n in 0..=droppable.len() {
            let shown = without(&droppable[..n]);
            if DENSE.into_iter().any(|dn| fits(pen, &shown, dn, (NAME_ONLY, false))) {
                return;
            }
        }
    }
    quarter_at(pen, ink, d, cols, &kept, tight, (NAME_ONLY, false));
}

/// Whether a tile is drawn in this picture at all: homework not in the morning, a tile from
/// outside once it was delivered, the recipe on a day with one.
fn shows(d: &DayData, e: &ColTile) -> bool {
    match e.key.as_str() {
        "rahmen.homework" => d.afternoon,
        RECIPE => d.dish.is_some(),
        k if ColTile::own(k) => true,
        _ => e.tile.is_some(),
    }
}

/// What every tile of the column is drawn from: the day and how tightly it is packed.
struct Col<'a> {
    d: &'a DayData,
    dn: Dense,
    /// The morning picture (not the afternoon's or the evening's).
    morning: bool,
    /// The day's recipe: its type size, and whether it has its steps.
    recipe: (f32, bool),
}

/// Where a tile goes: left edge, width, top, and the bottom it has to stay above.
#[derive(Clone, Copy)]
struct Place {
    x: f32,
    w: f32,
    y: f32,
    bottom: f32,
}

/// A drawn tile: where the next one starts (the gap included), and whether it got the room
/// it wants (false makes `draw_quarter` try a tighter packing).
struct Drawn {
    next: f32,
    fits: bool,
}

impl Drawn {
    /// A tile that ends at `end`: fits when that is above the bottom.
    fn ending(end: f32, p: Place, c: &Col) -> Drawn {
        Drawn { next: end + c.dn.gap, fits: end <= p.bottom }
    }
}

/// Draws a tile at `p`; None when it has nothing to show in this picture.
fn col_tile(pen: &mut Pen, ink: &Inks, c: &Col, e: &ColTile, p: Place) -> Option<Drawn> {
    match e.key.as_str() {
        "rahmen.weather" => Some(weather_tile(pen, ink, c, p)),
        "rahmen.timetable" => Some(Drawn::ending(day_timetable(pen, ink, c, p), p, c)),
        "rahmen.homework" => homework_tile(pen, ink, c, p),
        "rahmen.calendar" => Some(calendar_tile(pen, ink, c, p)),
        RECIPE => c.d.dish.as_ref().map(|r| recipe_tile(pen, ink, c, r, p)),
        _ => e.tile.as_ref().map(|t| outside_tile(pen, ink, c, t, p)),
    }
}

/// What is cooked today: in the morning the ingredients, later the steps too.
fn recipe_tile(pen: &mut Pen, ink: &Inks, c: &Col, r: &crate::recipes::Recipe, p: Place) -> Drawn {
    let (size, steps) = c.recipe;
    let short = crate::recipes::short_form(pen, r, p.w - 48.0, size, steps, !c.morning && !steps);
    let h = short.height + RECIPE_FRAME;
    let (ix, iy, iw) = tile(pen, ink, p.x, p.y, p.w, h);
    short.draw(pen, &look(ink), ix, iy, iw);
    Drawn::ending(p.y + h, p, c)
}

/// A tile from a source or a script, drawn as a small panel draws it, at the column's width.
fn outside_tile(pen: &mut Pen, ink: &Inks, c: &Col, t: &crate::tiles::Tile, p: Place) -> Drawn {
    let lk = look(ink);
    let now = c.d.at;
    let iw = p.w - 48.0;
    let inner = crate::board::column_height(pen, t, iw as i32, now);
    let h = inner as f32 + 24.0;
    let (ix, iy, iw) = tile(pen, ink, p.x, p.y, p.w, h);
    crate::board::draw_in_column(pen, &lk, t, (ix as i32, (iy - 12.0) as i32, iw as i32, inner), now, c.d.tz);
    Drawn::ending(p.y + h, p, c)
}

/// The column's inks as the small panels' drawing names them.
fn look(ink: &Inks) -> crate::inks::Look {
    crate::inks::Look {
        black: ink.black,
        white: ink.white,
        good: ink.green,
        warn: ink.yellow,
        bad: ink.red,
        busy: ink.blue,
        accent: ink.blue,
        stale: ink.red,
        good_fill: crate::inks::Fill::Solid,
        warn_fill: crate::inks::Fill::Solid,
        bad_fill: crate::inks::Fill::Solid,
        busy_fill: crate::inks::Fill::Solid,
    }
}

/// Date and weather, with the next hours underneath.
fn weather_tile(pen: &mut Pen, ink: &Inks, c: &Col, p: Place) -> Drawn {
    let (d, dn) = (c.d, c.dn);
    let mut weather = d.weather.clone();
    if !dn.hours {
        weather.hours.clear();
    }
    match dn.trip {
        0 => weather.trips.clear(),
        1 => {
            for t in &mut weather.trips {
                t.weather = None;
                t.ski.clear();
            }
        }
        _ => {}
    }
    // afternoon: tomorrow's weather rides along in the weather line, not in a row of its own
    if !c.morning && !d.evening {
        if let Some(t) = d.tomorrow.as_deref() {
            let (line, temp, next) = (&weather.line, t.weather.temp, &t.weather.line);
            weather.line = trh!("{line} · tomorrow {temp}° {next}", "{line} · morgen {temp}° {next}");
        }
    }
    let th = 150.0 + weather_extra(&weather);
    let (ix, iy, iw) = tile(pen, ink, p.x, p.y, p.w, th);
    // the evening's weather is tomorrow's
    let head = if d.evening {
        let day = short_date(d.date + chrono::Duration::days(1));
        trh!("Tomorrow {day}", "Morgen {day}")
    } else {
        short_date(d.date)
    };
    // the battery needs a little more room than the temperature under it
    let side = weather.battery.map_or(150.0, |b| battery_width(pen, b).max(66.0) + 84.0);
    let dw = pen.text_fit(true, 50.0, ix, iy + 48.0, iw - side, ink.black, &head);
    weather_body(pen, ink, &weather, ix, iy, iw, dw);
    Drawn::ending(p.y + th, p, c)
}

/// The timetable. Morning: today's on a school day, else the next day's (a free day before a
/// school day). Afternoon: today's and the next school day's, one row each. Evening: the next
/// school day's alone. Returns the bottom of the tile.
fn day_timetable(pen: &mut Pen, ink: &Inks, c: &Col, p: Place) -> f32 {
    let (d, dn, morning) = (c.d, c.dn, c.morning);
    let (x, y, w) = (p.x, p.y, p.w);
    let school = d.kids.iter().any(|k| !k.lessons.is_empty());
    let tomorrow = d.tomorrow.as_deref();
    let next_school = d.next_school.as_deref();
    if !morning && !d.evening && school && next_school.is_some() {
        return timetable_two(pen, ink, x, y, w, d, next_school.unwrap(), dn);
    }
    // a plain "Stundenplan" says nothing the blocks do not: only another day gets a title
    let tomorrow_title = |date: NaiveDate| {
        let day = short_date(date);
        trh!("Tomorrow, {day}", "Morgen, {day}")
    };
    let (title, src): (Option<String>, &DayData) = match (tomorrow, next_school) {
        _ if morning && school => (None, d),
        (Some(t), _) if morning && t.kids.iter().any(|k| !k.lessons.is_empty()) => (Some(tomorrow_title(t.date)), t),
        (_, Some(n)) if !morning => {
            let tm = Some(n.date) == tomorrow.map(|t| t.date);
            let day = short_date(n.date);
            (if tm && d.evening { None } else if tm { Some(tomorrow_title(n.date)) } else { Some(trh!("Timetable {day}", "Stundenplan {day}")) }, n)
        }
        _ => (None, d),
    };
    timetable_tile(pen, ink, x, y, w, title.as_deref(), src, dn)
}

/// The children's homework, in the afternoon and evening: always every entry, in full. A long
/// one wraps onto further lines, a word too long for a line (a link) breaks inside; nothing is
/// shortened or counted away. When room runs short the type gets smaller, down to 18 px, so the
/// calendar below keeps its heading and a line; beyond that the homework wins.
fn homework_tile(pen: &mut Pen, ink: &Inks, c: &Col, p: Place) -> Option<Drawn> {
    if c.morning {
        return None;
    }
    let hw: Vec<(&str, &str)> = c.d.kids.iter().flat_map(|k| k.homework.iter().map(move |h| (k.name.as_str(), h.as_str()))).collect();
    // the inner width of the tile, as `tile` will give it
    let iw = p.w - 48.0;
    // type size, first line's pitch, further lines' pitch
    const SIZES: [(f32, f32, f32); 4] = [(28.0, 44.0, 36.0), (25.0, 39.0, 32.0), (22.0, 34.0, 28.0), (18.0, 28.0, 23.0)];
    let lay = |pen: &Pen, (size, first, more): (f32, f32, f32)| {
        let ring = size * 36.0 / 28.0;
        let rows: Vec<(&str, f32, usize, Vec<String>)> = hw
            .iter()
            .map(|&(name, text)| {
                let nw = pen.width(true, size, name) + size * 10.0 / 28.0;
                // a long name: the text goes on the lines under it
                let (off, skip) = if nw > (iw - ring) * 0.4 { (0.0, 1) } else { (nw, 0) };
                (name, off, skip, wrap_whole(pen, size, text, iw - ring - off))
            })
            .collect();
        let h: f32 = rows.iter().map(|(_, _, skip, l)| first + (skip + l.len()).saturating_sub(1) as f32 * more).sum();
        (rows, NO_TITLE_H + h.max(first) + 36.0)
    };
    let room = p.bottom - p.y;
    let (size, first, more) = *SIZES.iter().find(|&&s| lay(pen, s).1 <= room).unwrap_or(&SIZES[3]);
    let (rows, h) = lay(pen, (size, first, more));
    let (ix, iy, _) = tile(pen, ink, p.x, p.y, p.w, h);
    let ring = size * 36.0 / 28.0;
    let mut ty = iy + NO_TITLE_H;
    if rows.is_empty() {
        pen.text(false, size, ix, ty + first - 10.0, ink.black, &trh!("no homework", "keine"));
    }
    for (name, off, skip, lines) in rows {
        let base = ty + first - 10.0;
        let k = size / 28.0;
        pen.ring((ix + 12.0 * k) as i32, (ty + (first - 10.0 - 10.0 * k)) as i32, (13.0 * k).round() as i32, (3.0 * k).round().max(2.0) as i32, ink.black, ink.white);
        pen.text(true, size, ix + ring, base, ink.black, name);
        for (i, line) in lines.iter().enumerate() {
            pen.text(false, size, ix + ring + off, base + (skip + i) as f32 * more, ink.black, line);
        }
        ty += first + (skip + lines.len()).saturating_sub(1) as f32 * more;
    }
    Some(Drawn::ending(p.y + h, p, c))
}

/// `text` in lines of at most `max_w`, by words; a word wider than a line is broken inside it.
/// Nothing is left out.
fn wrap_whole(pen: &Pen, size: f32, text: &str, max_w: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let joined = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if pen.width(false, size, &joined) <= max_w {
            cur = joined;
            continue;
        }
        if !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        for ch in word.chars() {
            let longer = format!("{cur}{ch}");
            if !cur.is_empty() && pen.width(false, size, &longer) > max_w {
                lines.push(std::mem::replace(&mut cur, ch.to_string()));
            } else {
                cur = longer;
            }
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

/// The adults' appointments: today's in the morning, in the afternoon today's and tomorrow's;
/// then multi-day entries of the coming days (away on business, a class trip). It takes the
/// room down to `p.bottom` and does not fit when that leaves it fewer than two or three entries.
fn calendar_tile(pen: &mut Pen, ink: &Inks, c: &Col, p: Place) -> Drawn {
    let (d, morning) = (c.d, c.morning);
    let ev = |e: &Event| Line(ink.blue, e.time.clone(), e.text.clone());
    let next: Vec<&Event> = d.tomorrow.as_deref().map(|t| t.events.iter().collect()).unwrap_or_default();
    let mut sections: Vec<Section> = vec![Section { kind: Sec::Today, title: trh!("Today", "Heute"), lines: d.events.iter().map(ev).collect() }];
    if !morning {
        let day = short_date(d.date + chrono::Duration::days(1));
        sections.push(Section { kind: Sec::Tomorrow, title: trh!("Tomorrow, {day}", "Morgen, {day}"), lines: next.into_iter().map(ev).collect() });
    }
    let spans: Vec<Line> = d.spans.iter().map(|s| Line(ink.green, s.who.clone(), format!("{} · {}", s.text, s.when(d.date)))).collect();
    sections.push(Section { kind: Sec::Coming, title: trh!("Coming days", "Die nächsten Tage"), lines: spans });
    let filled: Vec<&Section> = sections.iter().filter(|s| !s.lines.is_empty()).collect();
    // short of room: in the afternoon today's go first (mostly over), then the multi-day ones;
    // tomorrow's stay
    let drop: &[Sec] = if morning || d.evening { &[Sec::Coming] } else { &[Sec::Today, Sec::Coming] };
    // the calendar should show two or three entries, not just one line per section
    let n = filled.len();
    let entries: usize = filled.iter().map(|s| s.lines.len()).sum();
    let want = entries.min(3).max(n);
    let heads = if n > 1 { n } else { filled.iter().filter(|s| s.always_head()).count() };
    let room = p.bottom - p.y;
    let fits = TILE_FRAME + want.max(1) as f32 * LINE_H + heads as f32 * HEAD_H <= room;
    let end = sections_tile(pen, ink, p.x, p.y, p.w, sections, drop, room);
    Drawn { next: end + c.dn.gap, fits }
}

/// How one packing went: every tile got the room it wants; every tile is there at least.
struct Packed {
    wants: bool,
    complete: bool,
}

/// The tiles at one packing.
/// `cols`: one column for everything, or two: the first tile and, if it fits under it, the
/// second in the first column, the rest in the second.
fn quarter_at(pen: &mut Pen, ink: &Inks, d: &DayData, cols: &[(u32, u32, u32, u32)], tiles: &[&ColTile], dn: Dense, recipe: (f32, bool)) -> Packed {
    let pad = 28.0;
    // the battery is part of the weather tile; without that tile it stands under the last column
    let loose = d.weather.battery.filter(|_| !tiles.iter().any(|t| t.key == "rahmen.weather"));
    let battery_h = if loose.is_some() { 30.0 } else { 0.0 };
    // left edge, width, top and bottom of a column's tiles
    let inner = |r: (u32, u32, u32, u32)| (r.0 as f32 + pad + 4.0, r.2 as f32 - 2.0 * pad - 4.0, r.1 as f32 + pad, (r.1 + r.3) as f32 - pad - battery_h);
    let c = Col { d, dn, morning: !d.afternoon, recipe };
    let (x, w, top, bottom) = inner(cols[0]);
    let mut at = Place { x, w, y: top, bottom };
    let mut fits = true;
    let complete = std::cell::Cell::new(true);
    // the calendar takes what is left, minus what the tiles after it in its column need, but
    // keeps a heading and a line; the column's own tiles fit themselves into the room, one from
    // outside is drawn only where it fits whole
    let draw = |pen: &mut Pen, i: usize, at: &mut Place, fits: &mut bool, rest: &[&ColTile]| {
        let mut p = *at;
        if tiles[i].key == "rahmen.calendar" {
            let reserve = if rest.is_empty() { 0.0 } else { measure(ink, &c, rest, p) };
            p.bottom = (p.bottom - reserve).max(p.y + CAL_MIN).min(at.bottom);
            if p.bottom - p.y < CAL_MIN {
                complete.set(false);
            }
        } else if tiles[i].key == "rahmen.homework" && rest.iter().any(|t| t.key == "rahmen.calendar") {
            // the homework gets smaller before it pushes the calendar below off the picture
            p.bottom = (p.bottom - CAL_MIN - dn.gap).max(p.y);
        } else if tiles[i].tile.is_some() || tiles[i].key == RECIPE {
            let h = measure(ink, &c, &[tiles[i]], p);
            if h > 0.0 && p.y + h - dn.gap > p.bottom {
                *fits = false;
                complete.set(false);
                return;
            }
        }
        if let Some(t) = col_tile(pen, ink, &c, tiles[i], p) {
            at.y = t.next;
            if tiles[i].key != "rahmen.calendar" && !t.fits {
                complete.set(false);
            }
            *fits &= t.fits;
        }
    };
    let mut i = 0;
    if let Some(c2) = cols.get(1) {
        // a battery without the weather tile sits under the second column, not the first
        at.bottom = (cols[0].1 + cols[0].3) as f32 - pad;
        if i < tiles.len() {
            draw(pen, i, &mut at, &mut fits, &[]);
            i += 1;
        }
        let (cx, cw, ct, cb) = inner(*c2);
        let second = Place { x: cx, w: cw, y: ct, bottom: cb };
        if i < tiles.len() {
            let h = measure(ink, &c, &[tiles[i]], at);
            if at.y + h - dn.gap <= at.bottom {
                draw(pen, i, &mut at, &mut fits, &[]);
                at = second;
            } else {
                // too long under the first: it heads the second column, the first tile is alone
                fits &= at.y - dn.gap <= at.bottom;
                at = second;
                draw(pen, i, &mut at, &mut fits, &tiles[i + 1..]);
            }
            i += 1;
        } else {
            at = second;
        }
    }
    while i < tiles.len() {
        draw(pen, i, &mut at, &mut fits, &tiles[i + 1..]);
        i += 1;
    }
    if let Some(b) = loose {
        battery(pen, ink, at.x + at.w - 4.0, at.bottom + 11.0, b);
    }
    Packed { wants: fits, complete: complete.get() }
}

/// How much room `tiles` take one below the other from `p` on, the gaps included: drawn on a
/// picture of one pixel (the pen clips, the sizes are the same).
fn measure(ink: &Inks, c: &Col, tiles: &[&ColTile], p: Place) -> f32 {
    let mut scratch = RgbImage::new(1, 1);
    let mut sp = Pen::new(&mut scratch);
    let mut at = Place { bottom: f32::MAX, ..p };
    for e in tiles {
        if let Some(t) = col_tile(&mut sp, ink, c, e, at) {
            at.y = t.next;
        }
    }
    at.y - p.y
}

#[cfg(test)]
mod preview {
    use super::*;

    /// Renders the made-up day (morning, afternoon, evening, overlay, a long day) into the temp
    /// folder, in English and German, to look at:
    /// `cargo test --release preview_placeholder -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preview_placeholder() {
        let dir = std::env::temp_dir();
        // RAHMEN_PREVIEW_PHOTO=some.jpg for a real photo (e.g. the README example), else a gradient
        let photo = match std::env::var_os("RAHMEN_PREVIEW_PHOTO") {
            Some(p) => std::path::PathBuf::from(p),
            None => {
                let p = dir.join("rahmen-preview-photo.jpg");
                image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x / 7) as u8, (y / 5) as u8, 150])).save(&p).unwrap();
                p
            }
        };
        let disp = Display { mount: "landscape".into(), ..Display::default() };
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(); // a Tuesday
        for lang in ["en", "de"] {
            // the picture is drawn in the household language
            crate::i18n::set_household(lang);
            for (afternoon, evening) in [(false, false), (true, false), (true, true)] {
                let mut d = placeholder(date, afternoon, true).evening(evening);
                d.weather.battery = Some(if evening { Battery { pct: 15, days: 2, charging: false } } else { Battery { pct: 70, days: 15, charging: false } });
                let r = render(Layout::Quarter, &d, &PhotoIn { path: &photo, crop: None, caption: None }, &disp, &Tone::default()).unwrap();
                let out = dir.join(format!("rahmen-preview-{}-{lang}.jpg", if evening { "evening" } else if afternoon { "afternoon" } else { "morning" }));
                std::fs::write(&out, r.sim_jpeg).unwrap();
                println!("{}", out.display());
                let upright = Display { mount: "portrait_ccw".into(), ..Display::default() };
                let r = render(Layout::Strip, &d, &PhotoIn { path: &photo, crop: None, caption: None }, &upright, &Tone::default()).unwrap();
                let out = dir.join(format!("rahmen-preview-portrait-{}-{lang}.jpg", if evening { "evening" } else if afternoon { "afternoon" } else { "morning" }));
                std::fs::write(&out, r.sim_jpeg).unwrap();
                println!("{}", out.display());
            }
            // the photo alone with the weather box
            let mut w = placeholder(date, false, true).weather;
            w.battery = Some(Battery { pct: 45, days: 9, charging: false });
            let r = render_overlay(&w, &photo, None, "crop", None, &disp, &Tone::default()).unwrap();
            let out = dir.join(format!("rahmen-preview-overlay-{lang}.jpg"));
            std::fs::write(&out, r.sim_jpeg).unwrap();
            println!("{}", out.display());
            // a long day: eight periods with long abbreviations and a long note, morning and afternoon
            let long = |k: &mut Kid| {
                k.lessons = ["Abiff", "DEUT", "Mathe", "Bio", "Ph", "KIRS", "Sport", "Info"]
                    .iter()
                    .enumerate()
                    .map(|(i, s)| Lesson { subject: s.to_string(), status: if i == 5 { Status::Cancelled } else { Status::Normal }, no: i as u32 + 1 })
                    .collect();
                k.note = Some((
                    Status::Cancelled,
                    trh!(
                        "ends 11:20 · period 1 optional Christmas service in the town church, then school reports in the classroom",
                        "schon 11:20 Schluss · 1. Std. fakultativer Weihnachtsgottesdienst in der Stadtkirche, danach Zeugnisausgabe im Klassenzimmer"
                    ),
                ));
            };
            for afternoon in [false, true] {
                let mut d = placeholder(date, afternoon, true);
                long(&mut d.kids[0]);
                d.kids[0].homework = vec![trh!("Maths p. 112 no. 4–9", "Mathe S. 112 Nr. 4–9"), trh!("Biology prepare presentation", "Bio Referat vorbereiten")];
                if let Some(t) = d.tomorrow.as_mut() {
                    t.events.push(Event { time: "15:30".into(), text: trh!("Parent-teacher meeting", "Elterngespräch Schule") });
                    t.events.push(Event { time: "19:00".into(), text: trh!("Choir rehearsal", "Chorprobe") });
                }
                for k in d.kids.iter_mut().chain(d.next_school.iter_mut().flat_map(|n| n.kids.iter_mut())).chain(d.tomorrow.iter_mut().flat_map(|n| n.kids.iter_mut())) {
                    if k.name == "Ben" {
                        k.name = "Maximilian".into();
                    }
                }
                if let Some(n) = d.next_school.as_mut() {
                    long(&mut n.kids[0]);
                }
                if let Some(n) = d.tomorrow.as_mut() {
                    long(&mut n.kids[0]);
                }
                let r = render(Layout::Quarter, &d, &PhotoIn { path: &photo, crop: None, caption: None }, &disp, &Tone::default()).unwrap();
                let out = dir.join(format!("rahmen-preview-long-{}-{lang}.jpg", if afternoon { "afternoon" } else { "morning" }));
                std::fs::write(&out, r.sim_jpeg).unwrap();
                println!("{}", out.display());
            }
        }
    }
}

#[cfg(test)]
mod column {
    use super::*;
    use crate::tiles::{own, Body, Line as TLine, Tile};

    fn list_tile(key: &str, n: usize) -> Tile {
        own(key, format!("List {key}"), Body::List { lines: (0..n).map(|i| TLine::Plain(format!("line {i}"))).collect() }, 0)
    }
    fn ct(key: &str, keep: bool, tile: Option<Tile>) -> ColTile {
        ColTile { key: key.into(), keep, tile }
    }
    fn picture(d: &DayData) -> Vec<u8> {
        let disp = Display { mount: "landscape".into(), ..Display::default() };
        let photo = std::env::temp_dir().join("rahmen-column-test.jpg");
        if !photo.exists() {
            image::RgbImage::from_pixel(400, 300, image::Rgb([90, 120, 150])).save(&photo).unwrap();
        }
        render(Layout::Quarter, d, &PhotoIn { path: &photo, crop: None, caption: None }, &disp, &Tone::default()).unwrap().png
    }

    /// Only what the list holds makes the column appear: the calendar taken out, appointments
    /// alone do not; a delivered tile from outside does.
    #[test]
    fn content_is_what_the_list_shows() {
        let date = NaiveDate::from_ymd_opt(2027, 1, 16).unwrap(); // a Saturday: no lessons
        let mut d = placeholder(date, false, false);
        d.tomorrow.as_mut().unwrap().kids.clear();
        assert!(d.has_content(), "appointments, with the column's own four");
        d.column = vec![ct("rahmen.weather", true, None), ct("rahmen.timetable", true, None)];
        assert!(!d.has_content());
        d.column.push(ct("solar", false, None));
        assert!(!d.has_content(), "not delivered yet");
        d.column[2].tile = Some(list_tile("solar", 2));
        assert!(d.has_content());
    }

    /// The day's recipe shows only when listed and planned, and too long for the room it keeps
    /// the ingredients rather than go.
    #[test]
    fn the_days_recipe_in_the_column() {
        let recipe = |n: usize| crate::recipes::Recipe { title: "Eintopf".into(), ingredients: "1 Zwiebel\n2 Möhren".into(), steps: vec!["Alles fein würfeln und in etwas Öl anschwitzen."; n].join("\n"), ..Default::default() };
        let draw = |dish: Option<crate::recipes::Recipe>, listed: bool, afternoon: bool| {
            let mut d = placeholder(NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), afternoon, true);
            d.dish = dish;
            d.column = vec![ct("rahmen.weather", true, None)];
            if listed {
                d.column.push(ct(RECIPE, false, None));
            }
            let mut img = RgbImage::from_pixel(640, 1440, Rgb([255, 255, 255]));
            let ink = Inks::of(&Tone::default());
            draw_quarter(&mut Pen::new(&mut img), &ink, &d, &[(0, 0, 640, 1440)]);
            img
        };
        let without = draw(None, true, true);
        assert!(draw(Some(recipe(3)), false, true) == without);
        // in the morning the steps do not matter, later they do
        assert!(draw(Some(recipe(3)), true, false) == draw(Some(recipe(4)), true, false));
        assert!(draw(Some(recipe(3)), true, true) != draw(Some(recipe(4)), true, true));
        // far too long: ingredients only, whatever the steps say
        let long = draw(Some(recipe(80)), true, true);
        assert!(long != without && long == draw(Some(recipe(90)), true, true));
        // a tile below goes for the steps only when they fit then
        let over = |n: usize, below: bool| {
            let mut d = placeholder(NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), true, true);
            d.dish = Some(recipe(n));
            d.column = vec![ct(RECIPE, true, None)];
            if below {
                d.column.push(ct("solar", false, Some(list_tile("solar", 6))));
            }
            let mut img = RgbImage::from_pixel(640, 1440, Rgb([255, 255, 255]));
            draw_quarter(&mut Pen::new(&mut img), &Inks::of(&Tone::default()), &d, &[(0, 0, 640, 1440)]);
            img
        };
        let gone: Vec<bool> = (1..60).step_by(4).map(|n| over(n, true) == over(n, false)).collect();
        assert!(!gone[0] && gone.contains(&true) && gone.last() == Some(&false), "{gone:?}");
    }

    /// The standard four and the recipe, all kept, on a full afternoon: each of them is there,
    /// wherever the recipe stands. One that can never fit shows its name and pushes out no other.
    #[test]
    fn a_kept_recipe_leaves_the_others_their_place() {
        let day = || placeholder(NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), true, true);
        let ink = Inks::of(&Tone::default());
        let draw = |d: &DayData| {
            let mut img = RgbImage::from_pixel(640, 1440, Rgb([255, 255, 255]));
            draw_quarter(&mut Pen::new(&mut img), &ink, d, &[(0, 0, 640, 1440)]);
            img
        };
        let recipe = |n: usize| crate::recipes::Recipe { title: "Eintopf".into(), note: "4 Portionen".into(), ingredients: vec!["1 Dose Kidneybohnen (Abtropfgewicht 500 g)"; n].join("\n"), steps: "Alles fein würfeln und anschwitzen. ".repeat(50), ..Default::default() };
        for (at, n) in [(4, 12), (1, 12), (4, 16), (1, 16)] {
            let mut d = day();
            d.column = DEFAULT_COLUMN.iter().map(|k| ct(k, true, None)).collect();
            d.column.insert(at, ct(RECIPE, true, None));
            d.dish = Some(recipe(n));
            let with = draw(&d);
            // each tile matters to the picture: changing what it shows changes it
            let differs = |f: &dyn Fn(&mut DayData)| {
                let mut other = d.clone();
                f(&mut other);
                draw(&other) != with
            };
            assert!(differs(&|o| o.dish.as_mut().unwrap().title = "Auflauf".into()), "recipe at {at}");
            assert!(differs(&|o| o.tomorrow.as_mut().unwrap().events.iter_mut().chain(&mut o.events).for_each(|e| e.text = "Anders".into())), "calendar with the recipe at {at}");
        }
        let mut d = day();
        d.column = vec![ct("rahmen.weather", true, None), ct(RECIPE, true, None), ct("solar", false, Some(list_tile("solar", 3)))];
        d.dish = Some(recipe(90));
        let too_long = draw(&d);
        d.column[2].tile = None;
        assert!(too_long != draw(&d), "the tile below is there");
        d.dish.as_mut().unwrap().title = "Auflauf".into();
        d.column[2].tile = Some(list_tile("solar", 3));
        assert!(too_long != draw(&d), "and so is the name");
    }

    /// Too much for the column: tiles go from the bottom up, the kept ones stay.
    #[test]
    fn tiles_drop_from_the_bottom_kept_ones_stay() {
        crate::i18n::set_household("en");
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let base = placeholder(date, true, true);
        let with = |extra: &[(&str, bool)]| {
            let mut d = base.clone();
            d.column = vec![ct("rahmen.weather", true, None), ct("rahmen.calendar", true, None)];
            d.column.extend(extra.iter().map(|(k, keep)| ct(k, *keep, Some(list_tile(k, 8)))));
            picture(&d)
        };
        let all = with(&[("a", false), ("b", false), ("c", false), ("d", false), ("e", false)]);
        let fewer: Vec<Vec<u8>> = (0..5).map(|n| with(&[("a", false), ("b", false), ("c", false), ("d", false), ("e", false)][..n])).collect();
        let k = fewer.iter().position(|p| *p == all).expect("the full list drops some");
        assert!(k > 0 && k < 5, "{k} tiles stay");
        // keeping the last one: it stays, tiles above it go instead
        let kept = with(&[("a", false), ("b", false), ("c", false), ("d", false), ("e", true)]);
        let above = [("a", false), ("b", false), ("c", false), ("d", false)];
        let m = (0..4).position(|m| kept == with(&[&above[..m], &[("e", true)]].concat())).expect("e stays, some above go");
        assert_eq!(m + 1, k, "as many as before");
    }

    /// Homework is always shown in full: every entry, also the last of many in a crowded
    /// afternoon, and the end of a long one (it wraps, nothing is cut or counted away).
    #[test]
    fn homework_is_shown_in_full() {
        crate::i18n::set_household("en");
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut d = placeholder(date, true, true);
        for i in 0..9 {
            d.events.push(Event { time: format!("{}:00", 8 + i), text: format!("Appointment {i}") });
        }
        let long = "Maths workbook page 42 numbers 3 to 6 and the extra sheet with the fractions, checked by a parent";
        d.kids[0].homework = (0..6).map(|i| format!("Task {i}")).chain([long.to_string()]).collect();
        let before = picture(&d);
        let mut last = d.clone();
        *last.kids[0].homework.last_mut().unwrap() = long.replace("a parent", "a teacher");
        assert_ne!(before, picture(&last), "the end of the last, long entry is drawn");
        let mut fifth = d.clone();
        fifth.kids[0].homework[5] = "Task five".into();
        assert_ne!(before, picture(&fifth), "an entry far down is drawn");
        // a link too long for a line breaks inside, its end is drawn
        let link = "https://moodle.example.org/course/view.php?id=123456&section=7&task=fractions-extra-sheet";
        let mut url = d.clone();
        url.kids[0].homework.push(link.into());
        let mut url2 = url.clone();
        *url2.kids[0].homework.last_mut().unwrap() = link.replace("sheet", "shoot");
        assert_ne!(picture(&url), picture(&url2), "the end of a long link is drawn");
        // many: the type gets smaller, the last one still lands on the picture, and the
        // calendar keeps its heading
        let mut many = d.clone();
        many.kids[0].homework = (0..16).map(|i| format!("Task number {i} with a few words")).collect();
        let mut many2 = many.clone();
        many2.kids[0].homework[15] = "Task number 15 with other words".into();
        assert_ne!(picture(&many), picture(&many2), "the last of many is on the picture");
        let mut no_cal = many.clone();
        no_cal.events.clear();
        no_cal.spans.clear();
        if let Some(t) = no_cal.tomorrow.as_mut() {
            t.events.clear();
        }
        assert_ne!(picture(&many), picture(&no_cal), "the calendar is still drawn");
    }

    /// The calendar keeps a heading and a line, also under kept tiles that want all the room.
    #[test]
    fn the_calendar_does_not_vanish() {
        crate::i18n::set_household("en");
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut d = placeholder(date, true, true);
        let big: Vec<ColTile> = (0..4).map(|i| ct(&format!("big{i}"), true, Some(list_tile(&format!("big{i}"), 8)))).collect();
        d.column = [vec![ct("rahmen.weather", true, None), ct("rahmen.calendar", true, None)], big].concat();
        let with = picture(&d);
        d.events.clear();
        d.spans.clear();
        if let Some(t) = d.tomorrow.as_mut() {
            t.events.clear();
        }
        assert_ne!(with, picture(&d), "the appointments are drawn");
    }

    /// The render key follows what a tile shows, not when it was delivered.
    #[test]
    fn the_key_follows_what_a_tile_shows() {
        let key = |t: Tile| serde_json::to_string(&ct("solar", false, Some(t))).unwrap();
        let mut a = list_tile("solar", 2);
        let first = key(a.clone());
        a.updated += 60;
        a.changed += 60;
        assert_eq!(key(a.clone()), first, "the same again");
        a.label = "Solar".into();
        assert_ne!(key(a), first);
        assert_ne!(key(list_tile("solar", 3)), first);
    }

    /// A tile of the household's after the calendar gets its room: the calendar shrinks.
    #[test]
    fn the_calendar_leaves_room_below_it() {
        crate::i18n::set_household("en");
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut d = placeholder(date, true, true);
        for i in 0..20 {
            d.events.push(Event { time: format!("{}:00", 8 + i % 12), text: format!("Appointment {i}") });
        }
        d.column = vec![ct("rahmen.weather", true, None), ct("rahmen.calendar", true, None), ct("solar", true, Some(list_tile("solar", 3)))];
        let entries = d.entries();
        let tiles: Vec<&ColTile> = entries.iter().collect();
        let mut img = RgbImage::new(2560, 1440);
        let mut pen = Pen::new(&mut img);
        let ink = Inks::of(&Tone::default());
        let fits = DENSE.iter().any(|dn| quarter_at(&mut pen, &ink, &d, &Layout::Quarter.columns(), &tiles, *dn, (28.0, false)).wants);
        assert!(fits, "everything fits: the calendar shortened for the tile below it");
    }
}

#[cfg(test)]
mod preview_column {
    use super::*;
    use crate::tiles::{own, Body, Cell, Good, Line as TLine, Row, State};

    /// The household's own column with tiles from outside (#68), morning and afternoon, wide
    /// and upright, into the temp folder: `cargo test --release preview_column -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preview_column() {
        crate::i18n::set_household("de");
        let dir = std::env::temp_dir();
        let photo = dir.join("rahmen-preview-photo.jpg");
        image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x / 7) as u8, (y / 5) as u8, 150])).save(&photo).unwrap();
        let cell = |v: &str| Cell { state: None, value: v.into() };
        let row = |t: &str, c: &[&str]| TLine::Row(Row { text: t.into(), cells: c.iter().map(|v| cell(v)).collect(), indent: 0, head: false });
        let github = own("rahmen.github", "GitHub, 24 h".into(), Body::List { lines: vec![row("", &["Issues", "PRs", "Komm."]), row("rahmen", &["3", "5", "12"]), row("remora", &["", "2", "4"])] }, 0);
        let solar = own("solar.today", "Solar heute".into(), Body::Number { value: 14.2, unit: "kWh".into(), good: Good::Up, history: vec![9.0, 11.5, 6.2, 13.0, 14.2], state: None }, 0);
        let backup = own("backup", "Backup".into(), Body::Status { state: State::Ok, text: "heute 03:12, 41 GB".into() }, 0);
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        for afternoon in [false, true] {
            let mut d = placeholder(date, afternoon, true);
            d.column = vec![
                ColTile { key: "rahmen.weather".into(), keep: true, tile: None },
                ColTile { key: "rahmen.timetable".into(), keep: true, tile: None },
                ColTile { key: "solar.today".into(), keep: false, tile: Some(solar.clone()) },
                ColTile { key: "rahmen.calendar".into(), keep: true, tile: None },
                ColTile { key: "rahmen.github".into(), keep: false, tile: Some(github.clone()) },
                ColTile { key: "backup".into(), keep: false, tile: Some(backup.clone()) },
            ];
            let when = if afternoon { "afternoon" } else { "morning" };
            for (layout, mount, name) in [(Layout::Quarter, "landscape", "wide"), (Layout::Strip, "portrait_ccw", "upright")] {
                let disp = Display { mount: mount.into(), ..Display::default() };
                let r = render(layout, &d, &PhotoIn { path: &photo, crop: None, caption: None }, &disp, &Tone::default()).unwrap();
                let out = dir.join(format!("rahmen-column-{name}-{when}.jpg"));
                std::fs::write(&out, r.sim_jpeg).unwrap();
                println!("{}", out.display());
            }
        }
    }
}

#[cfg(test)]
mod golden {
    use super::*;

    /// Writes the column and the strip for many made-up days as PNGs into `RAHMEN_GOLDEN`,
    /// to compare two builds pixel for pixel before a change that should not alter the picture:
    /// `RAHMEN_GOLDEN=dir cargo test --release golden_renders -- --ignored`
    #[test]
    #[ignore]
    fn golden_renders() {
        let dir = std::path::PathBuf::from(std::env::var_os("RAHMEN_GOLDEN").expect("RAHMEN_GOLDEN"));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("photo.jpg");
        image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x / 7) as u8, (y / 5) as u8, 150])).save(&photo).unwrap();
        let wide = Display { mount: "landscape".into(), ..Display::default() };
        let upright = Display { mount: "portrait_ccw".into(), ..Display::default() };
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let friday = NaiveDate::from_ymd_opt(2027, 1, 15).unwrap();
        let crowd = |d: &mut DayData| {
            for i in 0..9 {
                d.events.push(Event { time: format!("{}:00", 8 + i), text: format!("Termin {i} mit einem recht langen Text") });
            }
            if let Some(t) = d.tomorrow.as_mut() {
                for i in 0..7 {
                    t.events.push(Event { time: format!("{}:30", 8 + i), text: format!("Morgen {i}") });
                }
            }
            for i in 0..5 {
                d.spans.push(Span { who: "Alex".into(), text: format!("Reise {i}"), from: d.date, to: d.date + chrono::Duration::days(2 + i) });
            }
            for k in &mut d.kids {
                k.homework = (0..5).map(|i| format!("Aufgabe {i}")).collect();
            }
        };
        // the weather tile in full: ski resorts, the second place, two holidays
        let rich = |d: &mut DayData| {
            let w = &mut d.weather;
            w.ski = vec![("Feldberg".into(), "40 cm Berg · 10 cm Tal · Lifte 12/14".into()), ("Belchen".into(), "25 cm Berg · Lifte 3/4".into())];
            w.away = Some(Away { place: "Sölden".into(), sky: Sky::Snow, temp: -4, line: "Schneefall, 30 cm".into() });
            let trip = |title: &str| TripView {
                title: title.into(),
                when: "noch 9 Tage".into(),
                weather: Some((Sky::Snow, "Sa 2.1.: -8 bis -2° Schnee".into())),
                ski: vec![("Sölden".into(), "130 cm Berg · 20 cm Tal".into())],
                todo: vec!["Skipässe kaufen".into()],
            };
            w.trips = vec![trip("Skiurlaub Sölden"), trip("Ostern Gardasee")];
        };
        // nobody at school: the timetable says so
        let no_kids = |d: &mut DayData| {
            d.kids.clear();
            if let Some(t) = d.tomorrow.as_mut() {
                t.kids.clear();
            }
            d.next_school = None;
        };
        // many children with notes: upright, the timetable moves to the second column
        let many_kids = |d: &mut DayData| {
            let more = |kids: &mut Vec<Kid>| {
                let base = kids.clone();
                for (i, k) in base.into_iter().enumerate() {
                    kids.push(Kid { name: format!("{}{}", k.name, i + 2), note: Some((Status::Cancelled, "ab der 3. Stunde frei, Ausflug ins Museum mit der ganzen Klasse".into())), ..k });
                }
            };
            more(&mut d.kids);
            if let Some(t) = d.tomorrow.as_mut() {
                more(&mut t.kids);
            }
            if let Some(n) = d.next_school.as_mut() {
                more(&mut n.kids);
            }
        };
        for lang in ["en", "de"] {
            crate::i18n::set_household(lang);
            let mut n = 0;
            for day in [date, friday] {
                for (afternoon, evening) in [(false, false), (true, false), (true, true)] {
                    for variant in 0..5 {
                        for battery in [false, true] {
                            if battery && variant > 1 {
                                continue;
                            }
                            let mut d = placeholder(day, afternoon, true).evening(evening);
                            match variant {
                                1 => crowd(&mut d),
                                2 => rich(&mut d),
                                3 => no_kids(&mut d),
                                4 => many_kids(&mut d),
                                _ => {}
                            }
                            if battery {
                                d.weather.battery = Some(Battery { pct: 15, days: 2, charging: false });
                            }
                            for (layout, disp) in [(Layout::Quarter, &wide), (Layout::Strip, &upright)] {
                                let r = render(layout, &d, &PhotoIn { path: &photo, crop: None, caption: None }, disp, &Tone::default()).unwrap();
                                std::fs::write(dir.join(format!("{lang}-{n:03}.png")), r.png).unwrap();
                                n += 1;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_both_languages() {
        let d = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        assert_eq!(short_date_in(d, Lang::De), "Di 12.1.");
        assert_eq!(short_date_in(d, Lang::En), "Tue 12 Jan");
    }

    #[test]
    fn waste_line_text() {
        let w = WasteLine { soon: "Morgen: Restmüll".into(), rest: "Papier Mi 7.1.".into() };
        assert_eq!(w.text(), "Morgen: Restmüll · Papier Mi 7.1.");
        assert_eq!(WasteLine { soon: String::new(), rest: "Papier Mi 7.1.".into() }.text(), "Papier Mi 7.1.");
    }
}

/// The landscape column stays byte for byte what it was before the portrait strip (#2).
#[cfg(test)]
mod same_as_before {
    use super::*;
    use sha2::Digest;

    #[test]
    fn column_digest() {
        let dir = std::env::temp_dir().join(format!("rahmen-qd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("p.jpg");
        image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x / 7) as u8, (y / 5) as u8, 150])).save(&photo).unwrap();
        let disp = Display { mount: "landscape".into(), ..Display::default() };
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let mut h = sha2::Sha256::new();
        for (afternoon, evening) in [(false, false), (true, false), (true, true)] {
            let mut d = placeholder(date, afternoon, true).evening(evening);
            d.weather.battery = Some(Battery { pct: 70, days: 15, charging: false });
            h.update(render(Layout::Quarter, &d, &PhotoIn { path: &photo, crop: None, caption: Some("Caption".into()) }, &disp, &Tone::default()).unwrap().png);
        }
        let d: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        println!("DIGEST {d}");
        assert_eq!(d, "892e5f5b3ff2cb32a7698e4cc123af758fca1c9f066ed3116ce216f3c69ee2d5");
    }
}

#[cfg(test)]
mod strip_tests {
    use super::*;

    fn photo() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rahmen-strip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.jpg");
        image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x / 7) as u8, (y / 5) as u8, 150])).save(&p).unwrap();
        p
    }

    #[test]
    fn a_full_first_column_hands_the_timetable_on() {
        let mut d = placeholder(NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), false, true);
        d.weather.away = Some(Away { place: "Sölden".into(), sky: Sky::Snow, temp: -6, line: "Schnee ab Mittag".into() });
        for n in ["Obergurgl", "Hochgurgl"] {
            d.weather.ski.push((n.to_string(), "120 cm Berg · 30 cm Tal · neu 10 cm · Lifte 20/24".into()));
        }
        d.weather.battery = Some(Battery { pct: 70, days: 15, charging: false });
        let ink = Inks::of(&Tone::default());
        let mut img = RgbImage::from_pixel(1440, 2560, image::Rgb(ink.white));
        draw_quarter(&mut Pen::new(&mut img), &ink, &d, &Layout::Strip.columns());
        // nothing runs off the bottom of the first column
        let (c, pad) = (Layout::Strip.columns()[0], 28);
        let below = (c.1 + c.3 - pad + 2..2560).flat_map(|y| (0..c.2).map(move |x| (x, y))).filter(|&(x, y)| img.get_pixel(x, y).0 != ink.white).count();
        assert_eq!(below, 0, "ink below the first column");
        // the second column starts with the timetable: ink right at its top
        let r = Layout::Strip.columns()[1];
        let top = (r.1 + 40..r.1 + 200).flat_map(|y| (r.0 + 40..r.0 + r.2 - 40).map(move |x| (x, y))).filter(|&(x, y)| img.get_pixel(x, y).0 != ink.white).count();
        assert!(top > 1000, "{top}");
    }

    #[test]
    fn the_strip_keeps_the_upper_part_of_a_tall_cutout() {
        // a 9:16 cutout of a 9:16 photo trimmed to 1440×1520: a third of the cut off the top
        let t = upper_trim(None, 900, 1600, 1440, 1520);
        let cut = 1.0 - t.h;
        assert!((t.y - cut / 3.0).abs() < 1e-4 && t.w > 0.999, "{t:?}");
    }

    #[test]
    fn a_portrait_frame_gets_the_strip() {
        let d = placeholder(NaiveDate::from_ymd_opt(2027, 1, 12).unwrap(), false, true);
        assert_eq!(layout_for("auto", &d, true), Some(Layout::Strip));
        assert_eq!(layout_for("quarter", &d, false), Some(Layout::Quarter));
        assert_eq!(layout_for("none", &d, true), None);
        assert_eq!(Layout::parse("strip"), Some(Layout::Strip));
        // upright the photo comes from its portrait cutout
        assert_eq!((Layout::Strip.format(), Layout::Quarter.format()), ("full_portrait", "wide"));
    }

    #[test]
    fn the_strip_draws_below_the_photo_in_both_columns() {
        let p = photo();
        let disp = Display { mount: "portrait_ccw".into(), ..Display::default() };
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        for (afternoon, evening) in [(false, false), (true, false), (true, true)] {
            let d = placeholder(date, afternoon, true).evening(evening);
            let r = render(Layout::Strip, &d, &PhotoIn { path: &p, crop: None, caption: None }, &disp, &Tone::default()).unwrap();
            let sim = image::load_from_memory(&r.sim_jpeg).unwrap().to_luma8();
            assert!(sim.height() > sim.width(), "upright preview");
            // both columns of the strip carry ink, the strip starts below the photo
            let (w, h) = (sim.width(), sim.height());
            let ink = |x0: u32, x1: u32| (h * 62 / 100..h * 95 / 100).flat_map(|y| (x0..x1).map(move |x| (x, y))).filter(|&(x, y)| sim.get_pixel(x, y)[0] < 100).count();
            assert!(ink(5, w / 2 - 5) > 500 && ink(w / 2 + 5, w - 5) > 500, "{afternoon} {evening}");
        }
        // and the column refuses a portrait panel
        let d = placeholder(date, false, true);
        assert!(render(Layout::Quarter, &d, &PhotoIn { path: &p, crop: None, caption: None }, &disp, &Tone::default()).is_err());
    }
}
