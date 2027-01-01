//! Which picture belongs to which time slot, when the panel wakes, and rendering ahead.
//!
//! A slot is one of the day's times on a given date. Weekdays and weekends have their own
//! times; holidays and vacation days use the weekend's. Each slot gets one photo, chosen
//! ahead of time so the frame is rendered before the panel wakes (a Pi 2 needs seconds).

use anyhow::Result;
use chrono::{Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Weekday};
use chrono_tz::Tz;
use rand::Rng;
use rusqlite::params;
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;

use crate::db::{now, Crop, Db, Photo, SlotRow};
use crate::info;
use crate::holidays;
use crate::library::Paths;
use crate::panels::{self, Hung};
use crate::recipes;
use crate::render;
use crate::settings::{Settings, Slot};
use crate::sources;
use crate::webcam;

static RENDER_LOCK: Mutex<()> = Mutex::new(());
/// One chooser at a time, so two callers can't store different photos for the same slot.
static CHOOSE_LOCK: Mutex<()> = Mutex::new(());

/// From this time on a picture after the first of the day is the evening one ("HH:MM").
pub const EVENING: &str = "18:00";

#[derive(Clone, Debug, Serialize)]
pub struct SlotAt {
    pub key: String,
    pub ts: i64,
    pub date: String,
    pub time: String,
    pub info: bool,
    pub first_of_day: bool,
    /// A later picture of the day from 18:00 on: everything about the next day.
    pub evening: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct DayInfo {
    /// weekday | weekend | holiday | vacation
    pub kind: &'static str,
    pub label: Option<String>,
}

pub struct Sched<'a> {
    pub db: &'a Db,
    pub s: Settings,
    pub tz: Tz,
}

impl<'a> Sched<'a> {
    /// The schedule as the household's main frame sees it: `s.display.mount` is how that
    /// frame hangs (`Db::main_frame`), so previews show what it gets. Another device's
    /// pictures come from `hung`.
    pub fn new(db: &'a Db) -> Sched<'a> {
        let mut s = db.settings();
        if let Some(d) = db.main_frame() {
            s.display.mount = d.hangs(&s.display.mount);
        }
        let tz = s.schedule.timezone.parse().unwrap_or(chrono_tz::Europe::Berlin);
        Sched { db, s, tz }
    }

    /// The same schedule for a frame that hangs as `mount` says.
    pub fn hung(&self, mount: &str) -> Sched<'a> {
        let mut s = self.s.clone();
        s.display.mount = mount.to_string();
        Sched { db: self.db, s, tz: self.tz }
    }

    /// The ways the connected large frames hang, this one's first.
    pub fn frame_mounts(&self) -> Vec<String> {
        let household = self.db.settings().display.mount;
        let mut all = vec![self.s.display.mount.clone()];
        for d in self.db.devices().iter().filter(|d| d.approved && !d.small()) {
            let m = d.hangs(&household);
            if !all.contains(&m) {
                all.push(m);
            }
        }
        all
    }

    // -- time --------------------------------------------------------------
    pub fn day_info(&self, d: NaiveDate) -> DayInfo {
        let sc = &self.s.schedule;
        if let Some(h) = holidays::holiday(self.db, sc, d) {
            if sc.holidays_as_weekend {
                return DayInfo { kind: "holiday", label: Some(h.to_string()) };
            }
        }
        if let Some(t) = self.s.info.trips.iter().find(|t| t.weekend && t.covers(d)) {
            return DayInfo { kind: "vacation", label: Some(t.title()) };
        }
        if matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
            DayInfo { kind: "weekend", label: None }
        } else {
            DayInfo { kind: "weekday", label: None }
        }
    }

    fn plan_for(&self, d: NaiveDate) -> Vec<Slot> {
        let sc = &self.s.schedule;
        let mut v = if self.day_info(d).kind == "weekday" { sc.weekday.clone() } else { sc.weekend.clone() };
        v.retain(|s| NaiveTime::parse_from_str(&s.time, "%H:%M").is_ok());
        v.sort_by(|a, b| a.time.cmp(&b.time));
        v.dedup_by(|a, b| a.time == b.time);
        v
    }

    pub fn date_of(&self, ts: i64) -> NaiveDate {
        self.tz.timestamp_opt(ts, 0).unwrap().date_naive()
    }

    /// All slots with start ≤ ts ≤ end, oldest first.
    pub fn slots_between(&self, start: i64, end: i64) -> Vec<SlotAt> {
        let mut out = vec![];
        let mut day = self.date_of(start) - Duration::days(1);
        let last = self.date_of(end);
        while day <= last {
            for (i, sl) in self.plan_for(day).iter().enumerate() {
                let t = NaiveTime::parse_from_str(&sl.time, "%H:%M").unwrap();
                let Some(local) = self.tz.from_local_datetime(&day.and_time(t)).earliest() else { continue };
                let ts = local.timestamp();
                if start <= ts && ts <= end {
                    out.push(SlotAt {
                        key: local.format("%Y-%m-%dT%H:%M").to_string(),
                        ts,
                        date: day.format("%Y-%m-%d").to_string(),
                        time: sl.time.clone(),
                        info: sl.info,
                        first_of_day: i == 0,
                        evening: i > 0 && sl.time.as_str() >= EVENING,
                    });
                }
            }
            day += Duration::days(1);
        }
        out
    }

    pub fn slot_by_key(&self, key: &str) -> Option<SlotAt> {
        let d = NaiveDate::parse_from_str(key.get(..10)?, "%Y-%m-%d").ok()?;
        let start = self.tz.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest()?.timestamp();
        self.slots_between(start, start + 86400 + 3600).into_iter().find(|s| s.key == key)
    }

    pub fn early_s(&self) -> i64 {
        60 * self.s.schedule.early_minutes.max(0)
    }

    /// The slot whose picture belongs on the glass now (a slot starts `early_minutes` early).
    pub fn current_slot(&self, now: i64) -> Option<SlotAt> {
        self.slots_between(now - 8 * 86400, now + self.early_s()).pop()
    }

    pub fn next_slot(&self, now: i64) -> Option<SlotAt> {
        self.slots_between(now + self.early_s() + 1, now + 8 * 86400).into_iter().next()
    }

    /// Unix time the panel should wake next.
    pub fn next_wake(&self, now: i64) -> i64 {
        if self.s.schedule.paused {
            // Paused: the picture stays, but wake once a day so the panel's clock gets
            // corrected and the pause can be lifted.
            if let Some(s) = self.slots_between(now + self.early_s() + 1, now + 3 * 86400).into_iter().find(|s| s.first_of_day) {
                return s.ts;
            }
        }
        self.next_slot(now).map(|s| s.ts).unwrap_or(now + 86400)
    }

    /// The slot the panel should show now. While paused, the last one it was sent.
    pub fn frame_slot(&self, now: i64) -> Option<SlotAt> {
        if self.s.schedule.paused {
            let last: Option<String> = self
                .db
                .conn()
                .query_row("SELECT slot_key FROM slots WHERE served_at IS NOT NULL ORDER BY slot_ts DESC LIMIT 1", [], |r| r.get(0))
                .ok();
            if let Some(s) = last.and_then(|k| self.slot_by_key(&k)) {
                return Some(s);
            }
        }
        self.current_slot(now)
    }

    // -- choosing ----------------------------------------------------------
    /// The slot's stored photo, if it is still the one to show.
    fn kept(&self, row: Option<&SlotRow>) -> Option<Photo> {
        let r = row?;
        let p = r.photo_id.and_then(|id| self.db.photo(id))?;
        // a served or pinned slot keeps its photo even if it left the pool since
        (p.in_pool() || r.served_at.is_some() || (r.pinned && p.deleted_at.is_none())).then_some(p)
    }

    pub fn photo_for(&self, slot: &SlotAt, create: bool) -> Option<Photo> {
        let row = self.db.slot(&slot.key);
        if let Some(p) = self.kept(row.as_ref()) {
            return Some(p);
        }
        // paused: a slot that was on the glass whose photo is gone is not chosen again
        if self.s.schedule.paused && row.as_ref().is_some_and(|r| r.served_at.is_some()) {
            return None;
        }
        if !create {
            return None;
        }
        let _g = CHOOSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // another caller may have chosen while we waited for the lock
        let row = self.db.slot(&slot.key);
        if let Some(p) = self.kept(row.as_ref()) {
            return Some(p);
        }
        if slot.first_of_day && row.as_ref().is_none_or(|r| !r.pinned) {
            let d = NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d").ok()?;
            let occ = self.db.occasions().into_iter().find(|o| {
                o.enabled && o.month == d.month() && o.day == d.day() && o.year.is_none_or(|y| y == d.year()) && o.photo_id.is_some()
            });
            if let Some(o) = occ {
                if let Some(p) = o.photo_id.and_then(|id| self.db.photo(id)).filter(|p| p.deleted_at.is_none()) {
                    self.db.put_slot(&slot.key, slot.ts, Some(p.id), true, Some(o.id));
                    return Some(p);
                }
            }
        }
        let p = self.choose(slot.ts, &[]);
        self.db.put_slot(&slot.key, slot.ts, p.as_ref().map(|p| p.id), false, None);
        p
    }

    pub fn choose(&self, slot_ts: i64, exclude: &[i64]) -> Option<Photo> {
        let sel = &self.s.selection;
        // webcams join by their rule: on holiday days before the photos, while there are no
        // photos, or in turn with them
        let (cams, mut pool): (Vec<Photo>, Vec<Photo>) = self.db.pool().into_iter().partition(|p| p.webcam.is_some());
        let rule = |p: &Photo| p.webcam.as_ref().map(|c| c.when.clone()).unwrap_or_default();
        let date = self.date_of(slot_ts);
        if self.s.info.trips.iter().any(|t| t.covers(date)) {
            let trip: Vec<&Photo> = cams.iter().filter(|p| rule(p) == "trip" && !exclude.contains(&p.id)).collect();
            if !trip.is_empty() {
                // several: the one shown least lately
                let last = self.db.slot_photos(0, slot_ts, 50);
                let age = |p: &&Photo| last.iter().position(|id| *id == p.id).unwrap_or(usize::MAX);
                return trip.into_iter().max_by_key(age).cloned();
            }
        }
        let no_photos = pool.is_empty();
        pool.extend(cams.into_iter().filter(|p| rule(p) == "always" || (rule(p) == "empty" && no_photos)));
        if pool.is_empty() {
            return None;
        }
        // Relax step by step until something is left: recent + the coming week,
        // then recent + the neighbouring day, then the slots right next to this one.
        let n_recent = (pool.len() as f64 * sel.avoid_recent_share) as i64;
        let recent = if n_recent > 0 { self.db.slot_photos(0, slot_ts, n_recent) } else { vec![] };
        let tiers: [(Vec<i64>, i64); 3] = [(recent.clone(), 8 * 86400), (recent, 86400), (self.db.slot_photos(0, slot_ts, 1), 43200)];
        let mut cands: Vec<&Photo> = vec![];
        for (before, ahead) in tiers {
            let mut blocked: HashSet<i64> = exclude.iter().copied().collect();
            blocked.extend(before);
            blocked.extend(self.db.slot_photos(slot_ts + 1, slot_ts + ahead, 1000));
            cands = pool.iter().filter(|p| !blocked.contains(&p.id)).collect();
            if !cands.is_empty() {
                break;
            }
        }
        if cands.is_empty() {
            cands = pool.iter().filter(|p| !exclude.contains(&p.id)).collect();
        }
        if cands.is_empty() {
            cands = pool.iter().collect();
        }
        if sel.avoid_same_day {
            let prev: Option<String> = self
                .db
                .conn()
                .query_row(
                    "SELECT p.taken_at FROM slots s JOIN photos p ON p.id=s.photo_id WHERE s.slot_ts < ? ORDER BY s.slot_ts DESC LIMIT 1",
                    [slot_ts],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            if let Some(day) = prev.as_deref().and_then(|d| d.get(..10)) {
                let other: Vec<&Photo> =
                    cands.iter().copied().filter(|p| p.taken_at.as_deref().and_then(|t| t.get(..10)) != Some(day)).collect();
                if !other.is_empty() {
                    cands = other;
                }
            }
        }
        let weights: Vec<f64> = cands.iter().map(|p| if p.favorite { sel.favorite_weight.max(0.1) } else { 1.0 }).collect();
        let total: f64 = weights.iter().sum();
        let mut x = rand::rng().random_range(0.0..total);
        for (p, w) in cands.iter().zip(&weights) {
            if x < *w {
                return Some((*p).clone());
            }
            x -= w;
        }
        cands.last().map(|p| (*p).clone())
    }

    pub fn pin(&self, slot: &SlotAt, photo_id: i64) {
        self.db.put_slot(&slot.key, slot.ts, Some(photo_id), true, None);
    }

    pub fn unpin(&self, slot: &SlotAt) {
        let _ = self.db.conn().execute("UPDATE slots SET pinned=0, occasion_id=NULL WHERE slot_key=?", [&slot.key]);
    }

    pub fn reroll(&self, slot: &SlotAt) -> Option<Photo> {
        let _g = CHOOSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cur = self.photo_for(slot, false).map(|p| p.id);
        let excl: Vec<i64> = cur.into_iter().collect();
        let p = self.choose(slot.ts, &excl);
        self.db.put_slot(&slot.key, slot.ts, p.as_ref().map(|p| p.id), false, None);
        p
    }

    pub fn mark_served(&self, slot: &SlotAt, photo: &Photo) {
        let c = self.db.conn();
        let n = c
            .execute("UPDATE slots SET served_at=? WHERE slot_key=? AND served_at IS NULL", params![now(), slot.key])
            .unwrap_or(0);
        if n > 0 {
            let _ = c.execute("UPDATE photos SET show_count=show_count+1, last_shown_at=? WHERE id=?", params![now(), photo.id]);
        }
    }

    /// The coming slots with their photos, chosen now so the programme can be seen and changed.
    pub fn programme(&self, days: i64) -> Vec<(SlotAt, Option<Photo>)> {
        let t = now();
        self.slots_between(t + self.early_s() + 1, t + days * 86400)
            .into_iter()
            .map(|s| {
                let p = self.photo_for(&s, true);
                (s, p)
            })
            .collect()
    }

    // -- rendering ---------------------------------------------------------
    pub fn render_key(&self, p: &Photo) -> String {
        format!("p{}r{}-{}", p.id, p.rev, self.s.render_hash())
    }

    /// What a slot's picture shows besides the photo: the column, if the day has something
    /// to tell (or the setting says always), and the day's data either way.
    pub fn slot_view(&self, slot: &SlotAt) -> Option<(Option<info::Layout>, info::DayData)> {
        let d = NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d").ok()?;
        let forced = self.s.display.info_layout == "quarter";
        let data = self.slot_data(slot, d, forced);
        let layout = info::layout_for(&self.s.display.info_layout, &data, self.s.display.portrait());
        Some((layout, data))
    }

    /// The weather for the overlay on a photo without the column, once a place is set.
    fn overlay_weather(&self, data: &info::DayData) -> Option<info::Weather> {
        self.s.info.weather.configured().then(|| data.weather.clone())
    }

    /// The crop a photo gets in a cutout format: the chosen one, else the best suitable
    /// suggestion, else None (the renderer centres it).
    pub fn crop_in_format(&self, p: &Photo, format: &str) -> Option<Crop> {
        let cuts = self.db.cutouts(p.id);
        cuts.iter()
            .find(|c| c.format == format && c.chosen)
            .map(|c| c.crop)
            // the portrait crop set in the photo editor
            .or_else(|| (format == "full_portrait" && p.fit_portrait == "crop").then_some(p.crop_portrait).flatten())
            .or_else(|| cuts.iter().find(|c| c.format == format && c.suitable).map(|c| c.crop))
            // a wide region without its own cutout takes the whole-panel one, centred to its aspect
            .or_else(|| if format == "wide" { cuts.iter().find(|c| c.format == "full_landscape" && c.chosen).map(|c| c.crop) } else { None })
    }

    /// The render key for what a slot shows: the photo alone, with the weather on it, or
    /// beside the column. The data's hash is part of it: a changed timetable makes a new picture.
    pub fn slot_render_key(&self, slot: &SlotAt, p: &Photo) -> String {
        let Some((layout, data)) = self.slot_view(slot) else { return self.render_key(p) };
        match layout {
            None => match self.overlay_weather(&data) {
                Some(w) => format!("{}-w{}-{}", self.render_key(p), info::VERSION, sources::weather_hash(&w)),
                None => self.render_key(p),
            },
            Some(l) => {
                let when: String = slot.key.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                format!("s{}-{}-p{}r{}-i{}-d{}-{}", when, l.key(), p.id, p.rev, info::VERSION, sources::data_hash(&data), self.s.render_hash())
            }
        }
    }

    /// Renders what a slot shows if that wasn't done yet; returns its key.
    pub fn ensure_slot_render(&self, paths: &Paths, slot: &SlotAt, p: &Photo) -> Result<String> {
        let Some((layout, data)) = self.slot_view(slot) else { return self.ensure_render(paths, p) };
        let weather = match layout {
            Some(_) => None,
            None => match self.overlay_weather(&data) {
                Some(w) => Some(w),
                None => return self.ensure_render(paths, p),
            },
        };
        let key = self.slot_render_key(slot, p);
        let png = paths.renders.join(format!("{key}.png"));
        if png.exists() {
            return Ok(key);
        }
        let _g = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if png.exists() {
            return Ok(key);
        }
        let t0 = std::time::Instant::now();
        let (r, what) = match (layout, weather) {
            (Some(layout), _) => (self.render_slot(paths, slot, p, layout)?, true),
            (None, Some(w)) => {
                let portrait = self.s.display.portrait();
                let caption = self.caption(p);
                (info::render_overlay(&w, &paths.original(p), p.crop_for(portrait), p.fit_for(portrait), caption.as_deref(), &self.s.display, &self.s.tone)?, false)
            }
            (None, None) => unreachable!(),
        };
        write_render(paths, &key, &r)?;
        let (id, secs) = (p.id, format!("{:.1}", t0.elapsed().as_secs_f32()));
        let msg = if what {
            trh!("Picture {id} with information prepared ({secs} s)", "Bild {id} mit Informationen vorbereitet ({secs} s)")
        } else {
            trh!("Picture {id} with weather prepared ({secs} s)", "Bild {id} mit Wetter vorbereitet ({secs} s)")
        };
        self.db.event("info", &msg, None);
        Ok(key)
    }

    /// What the information area shows for a slot: the sources' day, or the placeholder day
    /// while nothing is set up (or a fixed layout is being looked at on a weekend).
    pub fn slot_data(&self, slot: &SlotAt, date: NaiveDate, forced: bool) -> info::DayData {
        let afternoon = !slot.first_of_day;
        let mut d = sources::day_data(self.db, &self.s, date, afternoon, slot.evening).unwrap_or_else(|| info::placeholder(date, afternoon, forced).evening(slot.evening));
        d.column = sources::column(self.db, &self.s);
        // only for the tile: without it a planned dish changes no picture
        d.dish = d.column.iter().any(|c| c.key == info::RECIPE).then(|| recipes::of_day(self.db, date)).flatten().map(|r| recipes::Recipe { id: 0, updated: 0, source: String::new(), ..r });
        d.tz = self.tz;
        d.at = slot.ts;
        d.stale_from = d.column.iter().filter_map(|c| c.tile.as_ref()).filter(|t| t.stale(slot.ts)).map(|t| (t.key.clone(), t.updated)).collect();
        d
    }

    pub fn render_slot(&self, paths: &Paths, slot: &SlotAt, p: &Photo, layout: info::Layout) -> Result<render::Rendered> {
        let date = NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d")?;
        let forced = self.s.display.info_layout == "quarter";
        let data = self.slot_data(slot, date, forced);
        let path = paths.original(p);
        let photo = info::PhotoIn { path: &path, crop: self.crop_in_format(p, layout.format()), caption: self.caption(p) };
        info::render(layout, &data, &photo, &self.s.display, &self.s.tone)
    }

    /// Renders the photo for the current settings if that wasn't done yet; returns its key.
    pub fn ensure_render(&self, paths: &Paths, p: &Photo) -> Result<String> {
        let key = self.render_key(p);
        let png = paths.renders.join(format!("{key}.png"));
        if png.exists() {
            return Ok(key);
        }
        let _g = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if png.exists() {
            return Ok(key);
        }
        let t0 = std::time::Instant::now();
        let portrait = self.s.display.portrait();
        let r = match self.caption(p) {
            Some(c) => info::render_captioned(&paths.original(p), p.crop_for(portrait), p.fit_for(portrait), &c, &self.s.display, &self.s.tone)?,
            None => render::render_photo(&paths.original(p), p.crop_for(portrait), p.fit_for(portrait), &self.s.display, &self.s.tone)?,
        };
        write_render(paths, &key, &r)?;
        let (id, secs) = (p.id, format!("{:.1}", t0.elapsed().as_secs_f32()));
        self.db.event("info", &trh!("Picture {id} prepared ({secs} s)", "Bild {id} vorbereitet ({secs} s)"), None);
        Ok(key)
    }

    /// Renders the photo for a small panel if that wasn't done yet; returns its key
    /// (`<key>.bin` holds the frame, `<key>.sim.jpg` a preview).
    pub fn ensure_small_render(&self, paths: &Paths, p: &Photo, panel: &Hung) -> Result<String> {
        let key = format!("{}-{}", self.render_key(p), panel.key());
        let bin = paths.renders.join(format!("{key}.bin"));
        if bin.exists() {
            return Ok(key);
        }
        let _g = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if bin.exists() {
            return Ok(key);
        }
        let upright = panel.portrait();
        let (frame, sim) = panel.render(&paths.original(p), p.crop_for(upright), p.fit_for(upright), &self.s.display, &self.s.tone)?;
        let tmp = paths.renders.join(format!("{key}.part"));
        std::fs::write(paths.renders.join(format!("{key}.sim.jpg")), sim)?;
        std::fs::write(&tmp, frame)?;
        std::fs::rename(tmp, bin)?;
        Ok(key)
    }

    /// The small panels this household has connected, as photos are made for them, each kind once
    /// per way of hanging.
    fn small_panels(&self) -> Vec<Hung> {
        let mut all: Vec<Hung> = vec![];
        for d in self.db.devices().iter().filter(|d| d.approved) {
            if let Some(h) = panels::small(d.kind.as_deref()).map(|p| Hung::new(p, &d.hangs("")).taking(d.bits).for_photos()) {
                if !all.iter().any(|a| a.key() == h.key()) {
                    all.push(h);
                }
            }
        }
        all
    }

    /// The recipe for this frame, if that wasn't drawn yet; returns its key (`recipes.rs`).
    pub fn ensure_recipe_render(&self, paths: &Paths, r: &recipes::Recipe) -> Result<String> {
        let key = self.recipe_key(r);
        let png = paths.renders.join(format!("{key}.png"));
        if png.exists() {
            return Ok(key);
        }
        let _g = RENDER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if !png.exists() {
            write_render(paths, &key, &render::finish(&recipes::large(self, r), &self.s.display, &self.s.tone)?)?;
        }
        Ok(key)
    }

    pub fn recipe_key(&self, r: &recipes::Recipe) -> String {
        let text = [&r.title, &r.note, &r.ingredients, &r.steps].map(|s| s.as_str()).join("\0");
        let sha = sha1_smol::Sha1::from(text.as_bytes()).digest().to_string();
        format!("rc{}-{}-{}", recipes::VERSION, &sha[..16], self.s.render_hash())
    }

    pub fn ensure_test_pattern(&self, paths: &Paths) -> Result<String> {
        let key = format!("test-{}-{}", self.s.display.mount, self.s.render_hash());
        if !paths.renders.join(format!("{key}.png")).exists() {
            let r = render::test_pattern(&self.s.display, &self.s.tone)?;
            write_render(paths, &key, &r)?;
        }
        Ok(key)
    }

    /// A webcam's name and the time of its picture, drawn on it; None for a photo.
    pub fn caption(&self, p: &Photo) -> Option<String> {
        webcam::caption(p, self.tz)
    }

    /// A webcam chosen for a slot is fetched shortly before the slot wakes the frame. When
    /// that fails or the picture is too dark, the slot gets a photo instead (unless the
    /// webcam is pinned there, or nothing else is there).
    pub(crate) fn fresh_webcam(&self, paths: &Paths, slot: &SlotAt, p: Photo) -> Photo {
        let Some(cam) = &p.webcam else { return p };
        let row = self.db.slot(&slot.key);
        if row.as_ref().is_some_and(|r| r.served_at.is_some()) || !webcam::due(cam, slot.ts - self.early_s(), now()) {
            return p;
        }
        let res = webcam::refresh(self.db, paths, &p);
        let fresh = self.db.photo(p.id).unwrap_or(p);
        let name = fresh.filename.clone();
        let why = match res {
            Ok(false) => return fresh,
            Ok(true) => trh!("too dark", "zu dunkel"),
            Err(e) => e.to_string(),
        };
        let _g = CHOOSE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // the fetch took a while: the slot may have been pinned, changed or served since
        let row = self.db.slot(&slot.key);
        let still = row.as_ref().is_some_and(|r| r.photo_id == Some(fresh.id) && !r.pinned && r.served_at.is_none());
        if !still {
            self.db.event("warn", &trh!("Webcam {name}: {why}", "Webcam {name}: {why}"), None);
            // whatever the slot holds now (the webcam itself when it is pinned there)
            return self.photo_for(slot, false).unwrap_or(fresh);
        }
        let cams: Vec<i64> = self.db.pool().iter().filter(|x| x.webcam.is_some()).map(|x| x.id).collect();
        match self.choose(slot.ts, &cams).filter(|x| x.webcam.is_none()) {
            Some(alt) => {
                self.db.put_slot(&slot.key, slot.ts, Some(alt.id), false, None);
                let id = alt.id;
                self.db.event("info", &trh!("Webcam {name}: {why}, picture {id} instead", "Webcam {name}: {why}, stattdessen Bild {id}"), None);
                alt
            }
            None => fresh,
        }
    }

    /// Background job: choose and render the current and the next slot's photos.
    pub fn prepare_ahead(&self, paths: &Paths) {
        let t = now();
        let small = self.small_panels();
        // one picture per way a frame hangs, not per frame
        let frames: Vec<Sched> = self.frame_mounts().iter().map(|m| self.hung(m)).collect();
        // a recipe first: somebody is about to press the button
        if let Some((on, r)) = recipes::showing(self.db, t) {
            let household = self.db.settings().display.mount;
            for d in self.db.devices().iter().filter(|d| d.approved && !d.small() && on.panel.as_ref().is_none_or(|p| *p == d.device_id)) {
                if let Err(e) = self.hung(&d.hangs(&household)).ensure_recipe_render(paths, &r) {
                    self.db.event("error", &trh!("The recipe could not be prepared: {e}", "Das Rezept ließ sich nicht vorbereiten: {e}"), None);
                }
            }
        }
        for slot in [self.frame_slot(t), self.next_slot(t)].into_iter().flatten() {
            if let Some(p) = self.photo_for(&slot, true).map(|p| self.fresh_webcam(paths, &slot, p)) {
                for frame in &frames {
                    if let Err(e) = frame.ensure_slot_render(paths, &slot, &p) {
                        let id = p.id;
                        self.db.event("error", &trh!("Picture {id} could not be prepared: {e}", "Bild {id} ließ sich nicht vorbereiten: {e}"), None);
                    }
                }
                for panel in &small {
                    if let Err(e) = self.ensure_small_render(paths, &p, panel) {
                        let (id, name) = (p.id, panel.panel.name);
                        self.db.event("error", &trh!("Picture {id} could not be prepared for the {name}: {e}", "Bild {id} ließ sich für den {name} nicht vorbereiten: {e}"), None);
                    }
                }
            }
        }
    }

    pub fn prune_renders(&self, paths: &Paths) {
        let mut keep = HashSet::new();
        let t = now();
        let frames: Vec<Sched> = self.frame_mounts().iter().map(|m| self.hung(m)).collect();
        if let Some((_, r)) = recipes::showing(self.db, t) {
            keep.extend(frames.iter().map(|f| f.recipe_key(&r)));
        }
        for (s, p) in self.slots_between(t - 2 * 86400, t + 3 * 86400).iter().map(|s| (s, self.photo_for(s, false))) {
            if let Some(p) = p {
                for frame in &frames {
                    keep.insert(frame.render_key(&p));
                    keep.insert(frame.slot_render_key(s, &p));
                }
                for panel in panels::ALL.into_iter().flat_map(|p| [Some(p), p.grey]).flatten() {
                    keep.extend(crate::settings::MOUNTS.iter().map(|m| format!("{}-{}", self.render_key(&p), Hung::new(panel, m).key())));
                }
            }
        }
        let Ok(rd) = std::fs::read_dir(&paths.renders) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.split('.').next().unwrap_or("").to_string();
            let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).is_some_and(|a| a.as_secs() > 3600);
            if !keep.contains(&stem) && old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

fn write_render(paths: &Paths, key: &str, r: &render::Rendered) -> Result<()> {
    let png = paths.renders.join(format!("{key}.png"));
    let tmp = paths.renders.join(format!("{key}.part"));
    std::fs::write(paths.renders.join(format!("{key}.sim.jpg")), &r.sim_jpeg)?;
    std::fs::write(&tmp, &r.png)?;
    std::fs::rename(tmp, png)?;
    Ok(())
}
