//! Information on the picture: timetables, substitutions, homework, the adults' appointments
//! and the weather, laid out next to one or two photos.
//!
//! Three layouts for a landscape panel (2560×1440):
//!   band    – photo 2560×1120 on top, a 320 px strip below (quiet days, weekends)
//!   column  – photo 1280×1440 left (the "half panel" cutout), information right (school mornings)
//!   thirds  – two 853×1440 photos (the "narrow third" cutouts), information in the last third
//!   quarter – photo 1920×1440 (4:3), a 640 px column of tiles on the right (school days)
//!             (the timetable of the next school day in the afternoon and on free days,
//!             afternoons also the homework)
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
use crate::render::{self, Rendered};
use crate::settings::{Display, Tone};

static REGULAR: &[u8] = include_bytes!("../fonts/FiraSans-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../fonts/FiraSans-Bold.ttf");

/// Bump when the placeholder data or the drawing changes, so cached renders are redone.
pub const VERSION: u32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Layout {
    Band,
    Column,
    Thirds,
    Quarter,
}

impl Layout {
    pub fn key(self) -> &'static str {
        match self {
            Layout::Band => "band",
            Layout::Quarter => "quarter",
            Layout::Column => "column",
            Layout::Thirds => "thirds",
        }
    }
    pub fn parse(s: &str) -> Option<Layout> {
        match s {
            "band" => Some(Layout::Band),
            "quarter" => Some(Layout::Quarter),
            "column" => Some(Layout::Column),
            "thirds" => Some(Layout::Thirds),
            _ => None,
        }
    }
    /// The cutout format each photo region wants.
    pub fn format(self) -> &'static str {
        match self {
            Layout::Band => "full_landscape",
            Layout::Quarter => "wide",
            Layout::Column => "half",
            Layout::Thirds => "third",
        }
    }
    /// How many photos the layout shows.
    pub fn photos(self) -> usize {
        if self == Layout::Thirds { 2 } else { 1 }
    }
    /// Photo regions (x, y, w, h) on the logical landscape panel.
    fn photo_rects(self) -> Vec<(u32, u32, u32, u32)> {
        match self {
            Layout::Band => vec![(0, 0, 2560, 1120)],
            Layout::Quarter => vec![(0, 0, 1920, 1440)],
            Layout::Column => vec![(0, 0, 1280, 1440)],
            Layout::Thirds => vec![(0, 0, 853, 1440), (853, 0, 853, 1440)],
        }
    }
    fn info_rect(self) -> (u32, u32, u32, u32) {
        match self {
            Layout::Band => (0, 1120, 2560, 320),
            Layout::Quarter => (1920, 0, 640, 1440),
            Layout::Column => (1280, 0, 1280, 1440),
            Layout::Thirds => (1706, 0, 854, 1440),
        }
    }
}

/// Which layout a slot gets. `setting` is display.info_layout: auto | none | band | column | thirds
/// | demo (cycles through the three, one per slot, to look at them on the wall).
/// Weekdays always carry the timetables (the whole plan, every day, as wished).
pub fn layout_for(setting: &str, day_kind: &str, info_slot: bool, portrait: bool, slot_ts: i64) -> Option<Layout> {
    if portrait {
        return None; // the layouts are drawn for a landscape panel only
    }
    match setting {
        "none" => None,
        "demo" => Some([Layout::Quarter, Layout::Column, Layout::Thirds, Layout::Band][(slot_ts / 60).rem_euclid(4) as usize]),
        "auto" | "" => match (day_kind, info_slot) {
            ("weekday", _) => Some(Layout::Quarter),
            (_, true) => Some(Layout::Band),
            _ => None,
        },
        s => Layout::parse(s),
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
    /// The next day, as far as the sources know it (its own `tomorrow` is None).
    pub tomorrow: Option<Box<DayData>>,
}

const WEEKDAYS: [&str; 7] = ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"];
const MONTHS: [&str; 12] =
    ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"];

fn long_date(d: NaiveDate) -> String {
    format!("{}, {}. {}", WEEKDAYS[d.weekday().num_days_from_monday() as usize], d.day(), MONTHS[d.month0() as usize])
}

fn short_date(d: NaiveDate) -> String {
    format!("{} {}.{}.", &WEEKDAYS[d.weekday().num_days_from_monday() as usize][..2], d.day(), d.month())
}

fn lesson(s: &str, st: Status) -> Lesson {
    Lesson { subject: s.into(), status: st }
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
            note: Some((Cancelled, "3. Stunde entfällt · erst 9:40 los".into())),
            homework: vec!["Mathe S. 42, Nr. 3–6".into(), "Englisch Vokabeln Unit 4".into()],
        },
        Kid {
            name: "Ben".into(),
            lessons: vec![lesson("M", Normal), lesson("D", Normal), lesson("Ku", Normal), lesson("Ku", Normal), lesson("Ge", Substitution), lesson("E", Normal)],
            note: Some((Substitution, "5. Stunde Vertretung Frau Koch".into())),
            homework: vec!["Deutsch Lesetagebuch".into()],
        },
        Kid {
            name: "Lea".into(),
            lessons: vec![lesson("Rel", Normal), lesson("D", Normal), lesson("M", Normal), lesson("Mu", Changed), lesson("HSU", Normal)],
            note: Some((Changed, "4. Stunde in Raum 12".into())),
            homework: vec![],
        },
    ];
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
        Weather { sky: Sky::Cloud, temp: 4, line: "abends trocken".into(), hours }
    } else {
        let hours = vec![hc(8, Sky::Sun, -1), hc(10, Sky::SunCloud, 1), hc(12, Sky::Cloud, 3), hc(14, Sky::Rain, 3), hc(16, Sky::Rain, 2), hc(18, Sky::Cloud, 1)];
        Weather { sky: Sky::Rain, temp: 3, line: "Regen ab 14 Uhr · Schirm".into(), hours }
    };
    let events = vec![
        Event { time: "12:30".into(), text: "Zahnarzt Tim".into() },
        Event { time: "18:00".into(), text: "Elternabend Ben".into() },
    ];
    let tomorrow = {
        let t = date + chrono::Duration::days(1);
        let school_t = !matches!(t.weekday(), Weekday::Sat | Weekday::Sun);
        let l = |v: Vec<Lesson>| if school_t { v } else { vec![] };
        Box::new(DayData {
            date: t,
            weather: Weather { sky: Sky::Sun, temp: 8, line: "sonnig, kalt".into(), hours: vec![] },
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
                    note: school_t.then(|| (Cancelled, "1. Stunde entfällt · erst 8:35 los".into())),
                    homework: vec![],
                },
                Kid {
                    name: "Lea".into(),
                    lessons: l(vec![lesson("D", Normal), lesson("M", Normal), lesson("Sp", Changed), lesson("Sp", Changed), lesson("Rel", Normal)]),
                    note: school_t.then(|| (Changed, "Sport · Turnbeutel".into())),
                    homework: vec![],
                },
            ],
            events: vec![Event { time: "9:00".into(), text: "Kinderarzt Anna".into() }],
            afternoon: false,
            tomorrow: None,
        })
    };
    DayData { date, weather, kids, events, afternoon, tomorrow: Some(tomorrow) }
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

struct Pen<'a> {
    img: &'a mut RgbImage,
    regular: FontRef<'static>,
    bold: FontRef<'static>,
}

impl<'a> Pen<'a> {
    fn new(img: &'a mut RgbImage) -> Pen<'a> {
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

    fn width(&self, bold: bool, size: f32, text: &str) -> f32 {
        self.glyphs(bold, size, text).1
    }

    /// Draws `text` with its baseline at `y`; returns the width.
    fn text(&mut self, bold: bool, size: f32, x: f32, y: f32, color: [u8; 3], text: &str) -> f32 {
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
    fn text_fit(&mut self, bold: bool, size: f32, x: f32, y: f32, max_w: f32, color: [u8; 3], text: &str) -> f32 {
        let mut s = size;
        while s > size * 0.6 && self.width(bold, s, text) > max_w {
            s -= 2.0;
        }
        self.text(bold, s, x, y, color, text)
    }

    fn text_right(&mut self, bold: bool, size: f32, right: f32, y: f32, color: [u8; 3], text: &str) {
        let w = self.width(bold, size, text);
        self.text(bold, size, right - w, y, color, text);
    }

    fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: [u8; 3]) {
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
        let icon = (col * 0.5).min(44.0) as i32;
        for (i, h) in hours.iter().enumerate() {
            let cx = x + col * (i as f32 + 0.5);
            let label = format!("{} Uhr", h.hour);
            let lw = self.width(false, 20.0, &label);
            self.text(false, 20.0, cx - lw / 2.0, y + 18.0, ink.black, &label);
            self.sky(h.sky, (cx - icon as f32 / 2.0) as i32, (y + 26.0) as i32, icon, ink);
            let t = format!("{}°", h.temp);
            let tw = self.width(true, 26.0, &t);
            self.text(true, 26.0, cx - tw / 2.0, y + 32.0 + icon as f32 + 28.0, ink.black, &t);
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

// -- the three layouts ----------------------------------------------------------------

fn header(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, d: &DayData, size: f32) -> f32 {
    // date left, weather right, on one line
    let icon = (size * 1.5) as i32;
    pen.text_fit(true, size, x, y, w * 0.55, ink.black, &long_date(d.date));
    let t = format!("{}°", d.weather.temp);
    let tw = pen.width(true, size, &t);
    pen.text(true, size, x + w - tw, y, ink.black, &t);
    pen.sky(d.weather.sky, (x + w - tw - icon as f32 - size * 0.4) as i32, (y - size * 0.95) as i32, icon, ink);
    let sub = size * 0.62;
    pen.text_right(false, sub, x + w, y + sub * 1.3, ink.black, &d.weather.line);
    y + sub * 1.3
}

/// The periods as blocks: green normal, red cancelled, yellow substitution or change.
fn lesson_row(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, lessons: &[Lesson], h: f32) {
    if lessons.is_empty() {
        return;
    }
    let gap = h * 0.12;
    let bw = ((w + gap) / lessons.len().max(6) as f32 - gap).min(h * 1.9);
    let size = (h * 0.5).min(bw * 0.55);
    for (i, l) in lessons.iter().enumerate() {
        let bx = x + i as f32 * (bw + gap);
        let c = ink.status(l.status);
        pen.round_rect(bx as i32, y as i32, bw as i32, h as i32, (h * 0.12) as i32, c);
        let fg = if l.status == Status::Normal || l.status == Status::Cancelled { ink.white } else { ink.black };
        let tw = pen.width(true, size, &l.subject);
        pen.text(true, size, bx + (bw - tw) / 2.0, y + h * 0.68, fg, &l.subject);
        if l.status == Status::Cancelled {
            pen.rect((bx + bw * 0.15) as i32, (y + h * 0.5 - h * 0.04) as i32, (bw * 0.7) as i32, (h * 0.08) as i32, ink.white);
        }
    }
}

fn kid_block(pen: &mut Pen, ink: &Inks, x: f32, mut y: f32, w: f32, k: &Kid, scale: f32) -> f32 {
    let name = 54.0 * scale;
    pen.text(true, name, x, y, ink.black, &k.name);
    if !k.lessons.is_empty() {
        let bh = 76.0 * scale;
        lesson_row(pen, ink, x + name * 2.4, y - name * 0.78, w - name * 2.4, &k.lessons, bh);
        y += bh * 0.35;
    }
    if let Some((st, note)) = &k.note {
        y += 52.0 * scale;
        let c = match st {
            Status::Normal => ink.black,
            Status::Cancelled => ink.red,
            _ => ink.black,
        };
        if *st != Status::Normal {
            pen.rect(x as i32, (y - 34.0 * scale) as i32, (12.0 * scale) as i32, (44.0 * scale) as i32, ink.status(*st));
        }
        pen.text_fit(false, 42.0 * scale, x + 28.0 * scale, y, w - 28.0 * scale, c, note);
    }
    y + 40.0 * scale
}

fn events_block(pen: &mut Pen, ink: &Inks, x: f32, mut y: f32, w: f32, events: &[Event], scale: f32) -> f32 {
    for e in events {
        pen.rect(x as i32, (y - 32.0 * scale) as i32, (12.0 * scale) as i32, (42.0 * scale) as i32, ink.blue);
        let t = pen.text(true, 42.0 * scale, x + 28.0 * scale, y, ink.blue, &e.time);
        pen.text_fit(false, 42.0 * scale, x + 28.0 * scale + t + 18.0 * scale, y, w - t - 46.0 * scale, ink.black, &e.text);
        y += 58.0 * scale;
    }
    y
}

fn divider(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32) {
    pen.rect(x as i32, y as i32, w as i32, 3, ink.black);
}

fn draw_column(pen: &mut Pen, ink: &Inks, d: &DayData, rect: (u32, u32, u32, u32)) {
    let (rx, ry, rw, rh) = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
    let pad = 70.0;
    let (x, w) = (rx + pad, rw - 2.0 * pad);
    let mut y = header(pen, ink, x, ry + pad + 60.0, w, d, 72.0) + 50.0;
    divider(pen, ink, x, y, w);
    y += 130.0;
    // the timetables get the room: three children fill the column at this scale
    let s = 1.3;
    for k in &d.kids {
        y = kid_block(pen, ink, x, y, w, k, s) + 40.0;
    }
    if !d.events.is_empty() {
        divider(pen, ink, x, y - 20.0, w);
        y += 100.0;
        y = events_block(pen, ink, x, y, w, &d.events, 1.15);
    }
    let _ = (y, rh);
}

fn draw_thirds(pen: &mut Pen, ink: &Inks, d: &DayData, rect: (u32, u32, u32, u32)) {
    let (rx, ry, rw, _rh) = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
    let pad = 56.0;
    let (x, w) = (rx + pad, rw - 2.0 * pad);
    let s = 0.82;
    let mut y = ry + pad + 56.0;
    pen.text_fit(true, 58.0, x, y, w, ink.black, &short_date(d.date));
    let t = format!("{}°", d.weather.temp);
    let tw = pen.width(true, 58.0, &t);
    pen.text(true, 58.0, x + w - tw, y, ink.black, &t);
    pen.sky(d.weather.sky, (x + w - tw - 100.0) as i32, (y - 58.0) as i32, 84, ink);
    y += 48.0;
    pen.text_fit(false, 36.0, x, y, w, ink.black, &d.weather.line);
    y += 60.0;
    // homework
    let hw: Vec<(&str, &str)> = d.kids.iter().flat_map(|k| k.homework.iter().map(move |h| (k.name.as_str(), h.as_str()))).collect();
    divider(pen, ink, x, y, w);
    y += 70.0;
    pen.text(true, 46.0, x, y, ink.black, "Hausaufgaben");
    y += 64.0;
    if hw.is_empty() {
        pen.text(false, 38.0, x, y, ink.black, "keine");
        y += 56.0;
    }
    for (name, h) in hw {
        pen.ring((x + 16.0) as i32, (y - 14.0) as i32, 17, 4, ink.black, ink.white);
        let nw = pen.text(true, 38.0, x + 50.0, y, ink.black, name);
        pen.text_fit(false, 38.0, x + 50.0 + nw + 14.0, y, w - 64.0 - nw, ink.black, h);
        y += 56.0;
    }
    // tomorrow
    if let Some(t) = d.tomorrow.as_deref().filter(|_| d.afternoon) {
        y += 30.0;
        divider(pen, ink, x, y, w);
        y += 70.0;
        pen.text(true, 46.0, x, y, ink.black, &format!("Morgen, {}", short_date(t.date)));
        let tt = format!("{}°", t.weather.temp);
        let tw = pen.width(true, 46.0, &tt);
        pen.text(true, 46.0, x + w - tw, y, ink.black, &tt);
        pen.sky(t.weather.sky, (x + w - tw - 80.0) as i32, (y - 50.0) as i32, 66, ink);
        y += 44.0;
        pen.text_fit(false, 34.0, x, y, w, ink.black, &t.weather.line);
        y += 70.0;
        for k in &t.kids {
            y = kid_block(pen, ink, x, y, w, k, s) + 4.0;
        }
        if !t.events.is_empty() {
            y += 30.0;
            events_block(pen, ink, x, y, w, &t.events, s);
        }
    }
}

fn draw_band(pen: &mut Pen, ink: &Inks, d: &DayData, rect: (u32, u32, u32, u32)) {
    let (rx, ry, rw, rh) = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
    let pad = 60.0;
    let x = rx + pad;
    let base = ry + rh * 0.42;
    // date and weather on the left
    pen.text(true, 64.0, x, base, ink.black, &long_date(d.date));
    pen.sky(d.weather.sky, x as i32, (base + 20.0) as i32, 90, ink);
    pen.text(false, 44.0, x + 110.0, base + 84.0, ink.black, &format!("{}° · {}", d.weather.temp, d.weather.line));
    // the deviations as pills in the middle, the adults' events on the right
    let mut px = rx + rw * 0.40;
    let mut py = base - 10.0;
    let right = rx + rw - pad;
    let ev_w = 560.0;
    let pills: Vec<(Status, String)> = d
        .kids
        .iter()
        .filter_map(|k| k.note.as_ref().filter(|(s, _)| *s != Status::Normal).map(|(s, n)| (*s, format!("{}: {}", k.name, n))))
        .collect();
    let max_x = right - ev_w - 40.0;
    for (st, text) in pills {
        let size = 40.0;
        let tw = pen.width(true, size, &text).min(max_x - (rx + rw * 0.40));
        if px + tw + 40.0 > max_x {
            px = rx + rw * 0.40;
            py += 76.0;
        }
        let c = ink.status(st);
        pen.round_rect((px - 20.0) as i32, (py - 44.0) as i32, (tw + 40.0) as i32, 62, 14, c);
        let fg = if st == Status::Cancelled { ink.white } else { ink.black };
        pen.text_fit(true, size, px, py, tw, fg, &text);
        px += tw + 64.0;
    }
    let mut ey = base - 10.0;
    for e in &d.events {
        let t = pen.text(true, 40.0, right - ev_w, ey, ink.blue, &e.time);
        pen.text_fit(false, 40.0, right - ev_w + t + 18.0, ey, ev_w - t - 18.0, ink.black, &e.text);
        ey += 60.0;
    }
}

/// One photo for each region: path and the crop to use (None = centred).
pub struct PhotoIn<'a> {
    pub path: &'a Path,
    pub crop: Option<Crop>,
}

pub fn render(layout: Layout, d: &DayData, photos: &[PhotoIn], disp: &Display, t: &Tone) -> Result<Rendered> {
    let (tw, th) = disp.logical_size();
    anyhow::ensure!(tw > th, "info layouts need a landscape panel");
    let ink = Inks::of(t);
    let mut canvas = RgbImage::from_pixel(tw, th, Rgb(ink.white));
    let bg = if disp.background == "black" { [0, 0, 0] } else { [255, 255, 255] };
    for (rect, p) in layout.photo_rects().iter().zip(photos.iter().cycle()) {
        let img = render::open_photo(p.path)?;
        let mut part = render::compose(&img, rect.2, rect.3, "crop", p.crop, bg);
        render::apply_tone(&mut part, t);
        imageops::replace(&mut canvas, &part, rect.0 as i64, rect.1 as i64);
    }
    let info = layout.info_rect();
    {
        let mut pen = Pen::new(&mut canvas);
        pen.rect(info.0 as i32, info.1 as i32, info.2 as i32, info.3 as i32, ink.white);
        // a hairline between photo and information
        match layout {
            Layout::Band => pen.rect(0, info.1 as i32, tw as i32, 4, ink.black),
            _ => pen.rect(info.0 as i32, 0, 4, th as i32, ink.black),
        }
        match layout {
            Layout::Band => draw_band(&mut pen, &ink, d, info),
            Layout::Quarter => draw_quarter(&mut pen, &ink, d, info),
            Layout::Column => draw_column(&mut pen, &ink, d, info),
            Layout::Thirds => draw_thirds(&mut pen, &ink, d, info),
        }
    }
    let idx = render::quantize(&canvas, &t.measured, t.dither != "none");
    render::finish(&idx, disp, t)
}

// -- the quarter: a narrow column of tiles ---------------------------------------------

/// A white tile with a thin black border; returns the inner x, y, width.
fn tile(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, h: f32) -> (f32, f32, f32) {
    pen.round_rect(x as i32, y as i32, w as i32, h as i32, 18, ink.black);
    pen.round_rect(x as i32 + 3, y as i32 + 3, w as i32 - 6, h as i32 - 6, 15, ink.white);
    (x + 24.0, y + 24.0, w - 48.0)
}

fn tile_title(pen: &mut Pen, ink: &Inks, x: f32, y: f32, title: &str) -> f32 {
    pen.text(true, 32.0, x, y + 30.0, ink.black, title);
    y + 58.0
}

/// One line with a coloured bar: "Mia · 3. Stunde entfällt".
fn marked_line(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, color: [u8; 3], bold: &str, text: &str) -> f32 {
    pen.rect(x as i32, (y + 6.0) as i32, 8, 34, color);
    let bw = if bold.is_empty() { 0.0 } else { pen.text(true, 28.0, x + 22.0, y + 34.0, ink.black, bold) + 12.0 };
    pen.text_fit(false, 28.0, x + 22.0 + bw, y + 34.0, w - 22.0 - bw, ink.black, text);
    y + 44.0
}

/// The timetable tile: per child the name, the periods as coloured blocks (green as always,
/// red cancelled, yellow substitution or other change) and, when something is different,
/// the one line that says what. `weather` adds the day's weather under the title (tomorrow).
/// Returns the y below the tile.
fn timetable_tile(pen: &mut Pen, ink: &Inks, x: f32, y: f32, w: f32, title: &str, d: &DayData, weather: bool) -> f32 {
    let school = d.kids.iter().any(|k| !k.lessons.is_empty());
    let rows: Vec<&Kid> = if school { d.kids.iter().collect() } else { vec![] };
    let row_h = |k: &Kid| -> f32 {
        if k.lessons.is_empty() {
            44.0
        } else {
            70.0 + if k.note.as_ref().is_some_and(|(s, _)| *s != Status::Normal) { 36.0 } else { 0.0 }
        }
    };
    let extra = if weather { 44.0 } else { 0.0 };
    let body: f32 = if rows.is_empty() { 44.0 } else { rows.iter().map(|k| row_h(k)).sum() };
    let h = 58.0 + extra + body + 48.0;
    let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
    let mut ty = tile_title(pen, ink, ix, iy, title);
    if weather {
        let t = format!("{}° {}", d.weather.temp, d.weather.line);
        pen.text_fit(false, 28.0, ix, ty + 30.0, iw, ink.black, &t);
        ty += 44.0;
    }
    if rows.is_empty() {
        pen.text(false, 28.0, ix, ty + 34.0, ink.black, "schulfrei");
        return y + h;
    }
    // the blocks start in one column, after the longest name
    let nw = rows.iter().map(|k| pen.width(true, 32.0, &k.name)).fold(0.0_f32, f32::max).max(72.0) + 16.0;
    for k in rows {
        if k.lessons.is_empty() {
            // this child only: no school, or no data
            let nw2 = pen.text(true, 28.0, ix, ty + 34.0, ink.black, &k.name) + 12.0;
            let what = k.note.as_ref().map(|(_, n)| n.as_str()).unwrap_or("frei");
            pen.text_fit(false, 28.0, ix + nw2, ty + 34.0, iw - nw2, ink.black, what);
            ty += 44.0;
            continue;
        }
        pen.text(true, 32.0, ix, ty + 40.0, ink.black, &k.name);
        lesson_row(pen, ink, ix + nw, ty + 4.0, iw - nw, &k.lessons, 52.0);
        ty += 70.0;
        if let Some((st, note)) = k.note.as_ref().filter(|(s, _)| *s != Status::Normal) {
            pen.rect((ix + nw) as i32, (ty - 6.0) as i32, 8, 28, ink.status(*st));
            pen.text_fit(false, 26.0, ix + nw + 20.0, ty + 18.0, iw - nw - 20.0, ink.black, note);
            ty += 36.0;
        }
    }
    y + h
}

fn draw_quarter(pen: &mut Pen, ink: &Inks, d: &DayData, rect: (u32, u32, u32, u32)) {
    let (rx, ry, rw, rh) = (rect.0 as f32, rect.1 as f32, rect.2 as f32, rect.3 as f32);
    let pad = 28.0;
    let (x, w) = (rx + pad + 4.0, rw - 2.0 * pad - 4.0);
    let gap = 24.0;
    let mut y = ry + pad;
    let morning = !d.afternoon;
    let school = d.kids.iter().any(|k| !k.lessons.is_empty());

    // date and weather, with the next hours underneath
    let strip = if d.weather.hours.is_empty() { 0.0 } else { 118.0 };
    let th = 150.0 + strip;
    let (ix, iy, iw) = tile(pen, ink, x, y, w, th);
    pen.text_fit(true, 50.0, ix, iy + 48.0, iw - 150.0, ink.black, &short_date(d.date));
    let t = format!("{}°", d.weather.temp);
    let tw = pen.width(true, 44.0, &t);
    pen.text(true, 44.0, ix + iw - tw, iy + 46.0, ink.black, &t);
    pen.sky(d.weather.sky, (ix + iw - tw - 78.0) as i32, (iy - 6.0) as i32, 68, ink);
    pen.text_fit(false, 28.0, ix, iy + 100.0, iw, ink.black, &d.weather.line);
    if strip > 0.0 {
        pen.rect(ix as i32, (iy + 116.0) as i32, iw as i32, 2, ink.black);
        pen.hours(&d.weather.hours, ix, iy + 122.0, iw, ink);
    }
    y += th + gap;

    // the timetable: today's on a school morning, else the next day's (the afternoon, and a
    // free day before a school day); every period as a block, changes coloured and in words
    let tomorrow = d.tomorrow.as_deref();
    let (title, src): (String, &DayData) = match tomorrow {
        _ if morning && school => ("Stundenplan".into(), d),
        Some(t) if !morning || t.kids.iter().any(|k| !k.lessons.is_empty()) => (format!("Morgen, {}", short_date(t.date)), t),
        _ => ("Heute".into(), d),
    };
    y = timetable_tile(pen, ink, x, y, w, &title, src, !morning) + gap;

    if !morning {
        let hw: Vec<(&str, &str)> = d.kids.iter().flat_map(|k| k.homework.iter().map(move |h| (k.name.as_str(), h.as_str()))).collect();
        let h = 58.0 + hw.len().max(1) as f32 * 44.0 + 48.0;
        let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
        let mut ty = tile_title(pen, ink, ix, iy, "Hausaufgaben");
        if hw.is_empty() {
            pen.text(false, 28.0, ix, ty + 34.0, ink.black, "keine");
        }
        for (name, text) in hw {
            pen.ring((ix + 12.0) as i32, (ty + 24.0) as i32, 13, 3, ink.black, ink.white);
            let nw = pen.text(true, 28.0, ix + 36.0, ty + 34.0, ink.black, name) + 10.0;
            pen.text_fit(false, 28.0, ix + 36.0 + nw, ty + 34.0, iw - 36.0 - nw, ink.black, text);
            ty += 44.0;
        }
        y += h + gap;
    }

    // the adults' appointments
    let events: Vec<&Event> = if morning { d.events.iter().collect() } else { d.tomorrow.as_deref().map(|t| t.events.iter().collect()).unwrap_or_default() };
    let h = 58.0 + events.len().max(1) as f32 * 44.0 + 48.0;
    let (ix, iy, iw) = tile(pen, ink, x, y, w, h);
    let mut ty = tile_title(pen, ink, ix, iy, if morning { "Kalender" } else { "Kalender morgen" });
    if events.is_empty() {
        pen.text(false, 28.0, ix, ty + 34.0, ink.black, "keine Termine");
    }
    for e in events {
        ty = marked_line(pen, ink, ix, ty, iw, ink.blue, &e.time, &e.text);
    }
    let _ = (ty, rh);
}
