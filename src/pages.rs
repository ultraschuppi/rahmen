//! What a small panel shows and when: its pages and its schedule.
//!
//! A panel either mirrors the frame (the household's times, with one page the household chose:
//! the slot's photo, the photo with a strip of tiles, or a board) or has its own
//! schedule: a list of times, each naming a page. A page is a photo (optionally with a strip of
//! tiles under it) or a board of tiles. The large frame is not configured here; its settings
//! stay where they were.

use anyhow::Result;
use chrono::{Datelike, Days, NaiveDate, TimeZone};
use chrono_tz::Tz;
use image::{GrayImage, RgbImage};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::board::{self, Slot};
use crate::db::{now, Db, Photo};
use crate::library::Paths;
use crate::panels::Hung;
use crate::render;
use crate::sched::Sched;
use crate::tiles::{self, Tile};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS panel_config (device_id TEXT PRIMARY KEY, json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS panel_slots (
    device_id TEXT NOT NULL,
    ts        INTEGER NOT NULL,
    photo_id  INTEGER,
    PRIMARY KEY(device_id, ts)
);
"#;

const MAX_PAGES: usize = 12;
const MAX_ENTRIES: usize = 24;
/// A refresh takes half a minute and flickers: no page changes more often than this.
const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

// unknown fields are ignored, as for `PanelConfig`: an older server must read what a newer one
// stored, or its next save would overwrite the pages with defaults (#62)
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Page {
    /// "photo" (a picture from the library; tiles become a strip under it) or "board" (tiles only).
    pub kind: String,
    /// Heading of a board.
    pub title: String,
    /// Keys of the tiles, in reading order: up to 6 on a board, up to 3 under a photo.
    pub tiles: Vec<String>,
    /// Board only: the first tile leads, a full-height column beside up to four others (#51).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lead: bool,
    /// The token that made this page (#62); none for the household's. A token below `all`
    /// changes only its own pages and the times that show them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// "mon" … "sun"; every day when empty.
    pub days: Vec<String>,
    /// "HH:MM": when the page is shown, or the first time when it repeats.
    pub from: String,
    /// With `every_minutes`: the last time of the day, "HH:MM".
    pub until: Option<String>,
    /// Show the page again every so many minutes until `until` (it only refreshes when it changed).
    pub every_minutes: Option<u32>,
    /// Name of the page.
    pub page: String,
    /// The token that made this time (#62); none for the household's. A token replaces only
    /// its own times, whichever page the others' name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

// unknown fields are ignored, not refused: a server one version older must still read what a
// newer one stored, or a save there would overwrite the pages with defaults (#52 review)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelConfig {
    /// "mirror": the frame's times, showing `mirror`. "own": the schedule below.
    pub mode: String,
    /// What a mirroring panel shows at each of the frame's times: the frame's photo (with a
    /// strip of tiles when it names some) or a board.
    pub mirror: Page,
    pub pages: BTreeMap<String, Page>,
    pub schedule: Vec<Entry>,
    /// On mains power (#52): it looks every minute, and a changed page reaches it as soon as
    /// `redraw_minutes` have passed since its last new picture. Only for panels with our firmware.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub powered: bool,
    /// The shortest time between two new pictures when powered; none = the inks' `min_every`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redraw_minutes: Option<u32>,
}

impl Default for PanelConfig {
    fn default() -> Self {
        PanelConfig { mode: "mirror".into(), mirror: Page { kind: "photo".into(), ..Default::default() }, pages: BTreeMap::new(), schedule: Vec::new(), powered: false, redraw_minutes: None }
    }
}

/// How often a panel on mains power looks, in seconds.
pub const LOOK: i64 = 60;

fn seconds(hhmm: &str) -> Option<u32> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 3600 + m * 60)
}

/// A lead (#51) only on a board, and with at most `board::MAX_LEAD` tiles.
#[cfg(test)]
#[test]
fn a_lead_is_checked() {
    let page = |kind: &str, n: usize| Page { kind: kind.into(), title: String::new(), tiles: (0..n).map(|i| format!("t{i}")).collect(), lead: true, owner: None };
    let mut p = page("board", 5);
    assert!(check_page(&mut p, "x").is_ok() && p.lead);
    assert!(check_page(&mut page("board", 6), "x").is_err());
    let mut p = page("photo", 2);
    assert!(check_page(&mut p, "x").is_ok() && !p.lead);
    // without a lead nothing is written: configs stored before stay as they were
    assert_eq!(serde_json::to_string(&Page { kind: "board".into(), ..Default::default() }).unwrap(), r#"{"kind":"board","title":"","tiles":[]}"#);
}

fn check_page(page: &mut Page, name: &str) -> Result<(), String> {
    let max = match page.kind.as_str() {
        "board" => board::MAX_BOARD,
        "photo" => board::MAX_STRIP,
        other => return Err(tr!("Page “{name}”: kind “{other}” is neither photo nor board.", "Seite „{name}“: Art „{other}“ ist weder photo noch board.")),
    };
    if page.tiles.len() > max {
        return Err(tr!("Page “{name}” takes at most {max} tiles.", "Seite „{name}“ fasst höchstens {max} Kacheln."));
    }
    if page.lead && page.kind == "board" && page.tiles.len() > board::MAX_LEAD {
        let max = board::MAX_LEAD;
        return Err(tr!("Page “{name}”: with a leading tile at most {max} tiles.", "Seite „{name}“: Mit führender Kachel höchstens {max} Kacheln."));
    }
    // only a board has a lead
    page.lead &= page.kind == "board";
    if let Some(bad) = page.tiles.iter().find(|k| !tiles::valid_key(k)) {
        return Err(tr!("Page “{name}”: “{bad}” is not the name of a tile.", "Seite „{name}“: „{bad}“ ist kein Kachelname."));
    }
    page.title = page.title.trim().chars().take(40).collect();
    Ok(())
}

impl PanelConfig {
    pub fn own(&self) -> bool {
        self.mode == "own" && !self.schedule.is_empty()
    }

    /// Checks everything and tidies what is harmless (case of days, spaces).
    /// `min_every`: the shortest time between two looks the panel's inks allow, in minutes;
    /// `min_redraw`: the shortest gap between two pictures a powered panel may be given.
    pub fn validate(&mut self, min_every: u32, min_redraw: u32) -> Result<(), String> {
        if let Some(r) = self.redraw_minutes {
            if r < min_redraw {
                return Err(tr!(
                    "On this panel at most one new picture every {min_redraw} minutes: its maker recommends no shorter gap.",
                    "Auf diesem Panel höchstens alle {min_redraw} Minuten ein neues Bild: Kürzer empfiehlt der Hersteller nicht."
                ));
            }
            if r > 1440 {
                return Err(tr!("A new picture at least once a day: 1440 minutes at most.", "Mindestens einmal am Tag ein neues Bild: höchstens 1440 Minuten."));
            }
        }
        // a powered panel repeats a page as often as it may get a new picture, and no more often
        let min_every = if self.powered { self.redraw_minutes.unwrap_or(min_every) } else { min_every };
        if !["mirror", "own"].contains(&self.mode.as_str()) {
            return Err(tr!("Mode: mirror or own.", "Modus: mirror oder own."));
        }
        if self.pages.len() > MAX_PAGES || self.schedule.len() > MAX_ENTRIES {
            return Err(tr!("At most {MAX_PAGES} pages and {MAX_ENTRIES} times.", "Höchstens {MAX_PAGES} Seiten und {MAX_ENTRIES} Zeiten."));
        }
        check_page(&mut self.mirror, &tr!("Like the frame", "Wie der Rahmen"))?;
        for (name, page) in &mut self.pages {
            if !tiles::valid_key(name) {
                return Err(tr!("Page name “{name}”: 1 to 64 of a-z, 0-9, '.', '_', '-'.", "Seitenname „{name}“: 1 bis 64 Zeichen aus a-z, 0-9, '.', '_', '-'."));
            }
            check_page(page, name)?;
        }
        for (i, e) in self.schedule.iter_mut().enumerate() {
            let n = i + 1;
            if !self.pages.contains_key(&e.page) {
                let page = &e.page;
                return Err(tr!("Time {n}: there is no page “{page}”.", "Zeit {n}: Es gibt keine Seite „{page}“."));
            }
            e.days = e.days.iter().map(|d| d.trim().to_lowercase().chars().take(3).collect()).collect();
            if let Some(bad) = e.days.iter().find(|d| !DAYS.contains(&d.as_str())) {
                return Err(tr!("Time {n}: “{bad}” is not a day (mon … sun).", "Zeit {n}: „{bad}“ ist kein Tag (mon … sun)."));
            }
            let from = seconds(&e.from).ok_or_else(|| tr!("Time {n}: the time must be HH:MM.", "Zeit {n}: Die Uhrzeit muss HH:MM sein."))?;
            match (e.every_minutes, &e.until) {
                (None, None) => {}
                (Some(every), Some(until)) => {
                    if every < min_every {
                        return Err(tr!("Time {n}: at least {min_every} minutes between two looks.", "Zeit {n}: mindestens {min_every} Minuten zwischen zweimal Nachsehen."));
                    }
                    let until = seconds(until).ok_or_else(|| tr!("Time {n}: “until” must be HH:MM.", "Zeit {n}: „bis“ muss HH:MM sein."))?;
                    if until < from {
                        return Err(tr!("Time {n}: it ends before it starts.", "Zeit {n}: Das Ende liegt vor dem Anfang."));
                    }
                }
                _ => return Err(tr!("Time {n}: “every … minutes” and “until” go together.", "Zeit {n}: „alle … Minuten“ und „bis“ gehören zusammen.")),
            }
        }
        if self.mode == "own" && self.schedule.is_empty() {
            return Err(tr!("Its own pages need at least one time in the schedule.", "Eigene Seiten brauchen mindestens eine Zeit im Zeitplan."));
        }
        Ok(())
    }

    /// The times of one day with their pages, in order. Where two entries name the same time the
    /// later entry counts.
    fn slots_on(&self, tz: Tz, date: NaiveDate) -> Vec<(i64, &str)> {
        let day = DAYS[date.weekday().num_days_from_monday() as usize];
        let mut at: BTreeMap<u32, &str> = BTreeMap::new();
        for e in self.schedule.iter().filter(|e| e.days.is_empty() || e.days.iter().any(|d| d == day)) {
            let Some(from) = seconds(&e.from) else { continue };
            let (until, every) = match (e.until.as_deref().and_then(seconds), e.every_minutes) {
                (Some(u), Some(m)) if m > 0 => (u, m * 60),
                _ => (from, 86_400),
            };
            let mut s = from;
            while s <= until {
                at.insert(s, &e.page);
                s += every;
            }
        }
        at.into_iter()
            .filter_map(|(s, page)| {
                let local = date.and_hms_opt(s / 3600, s % 3600 / 60, 0)?;
                Some((tz.from_local_datetime(&local).earliest()?.timestamp(), page))
            })
            .collect()
    }

    /// The time and page that are on now, and when the next one starts.
    pub fn plan(&self, tz: Tz, t: i64) -> (Option<(i64, &str)>, Option<i64>) {
        let today = tz.timestamp_opt(t, 0).single().map(|d| d.date_naive()).unwrap_or_default();
        let current = (0..8u64).find_map(|back| self.slots_on(tz, today - Days::new(back)).into_iter().rfind(|(ts, _)| *ts <= t));
        let next = (0..8u64).find_map(|ahead| self.slots_on(tz, today + Days::new(ahead)).into_iter().find(|(ts, _)| *ts > t)).map(|(ts, _)| ts);
        (current, next)
    }
}

pub fn config(db: &Db, device_id: &str) -> PanelConfig {
    let json: Option<String> = db.conn().query_row("SELECT json FROM panel_config WHERE device_id=?", [device_id], |r| r.get(0)).optional().ok().flatten();
    json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default()
}

pub fn save_config(db: &Db, device_id: &str, cfg: &mut PanelConfig) -> Result<(), String> {
    let panel = db.device(device_id).and_then(|d| crate::panels::small(d.kind.as_deref()));
    let inks = panel.map_or(&crate::inks::SPECTRA6, |p| p.inks);
    // a picture address fetches when its own device decides: being powered means nothing there
    if panel.is_some_and(|p| !p.firmware) {
        cfg.powered = false;
        cfg.redraw_minutes = None;
    }
    // off mains power, repeats shorter than the inks allow are raised to that, not refused
    if !cfg.powered {
        for e in &mut cfg.schedule {
            if let Some(every) = e.every_minutes.as_mut() {
                *every = (*every).max(inks.min_every);
            }
        }
    }
    cfg.validate(inks.min_every, inks.min_redraw)?;
    forget_drawn(db, device_id);
    let json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    db.conn()
        .execute("INSERT INTO panel_config(device_id, json) VALUES(?,?) ON CONFLICT(device_id) DO UPDATE SET json=excluded.json", params![device_id, json])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// A picture for a panel: its fingerprint and the bytes the panel paints.
pub struct Frame {
    pub key: String,
    pub bytes: Vec<u8>,
    /// Bits per pixel in `bytes`: photos may have more than the panel's plain format (`Hung::for_photos`).
    pub bits: u8,
}

pub struct Shown {
    pub wake_at: i64,
    pub frame: Option<Frame>,
    /// Which page or slot this is, with its photo: a new one is never held back (#52).
    pub slot: String,
    /// Powered and too soon after the last new picture: the panel keeps what it has.
    pub held: bool,
}

fn drawn_key(device_id: &str) -> String {
    format!("panel.drawn.{device_id}")
}

/// Whatever the household changed (pages, how it hangs): the next picture goes out at once.
pub fn forget_drawn(db: &Db, device_id: &str) {
    let _ = db.conn().execute("DELETE FROM settings WHERE key=?", [drawn_key(device_id)]);
}

/// Whether a panel set to mains power runs on its battery after all: its level fell by 10
/// points within six hours, or is at half or below. It then gets the normal times until the
/// level is back (charging), and the household is told once a day.
pub fn on_battery(db: &Db, device_id: &str, t: i64) -> bool {
    // a panel that says it is charging is on power, whatever its level
    let charging: Option<i64> = db.conn().query_row("SELECT charging FROM telemetry WHERE device_id=? ORDER BY at DESC, rowid DESC LIMIT 1", [device_id], |r| r.get(0)).optional().ok().flatten().flatten();
    if charging == Some(1) {
        return false;
    }
    let row: Option<(Option<f64>, Option<f64>)> = db
        .conn()
        .query_row(
            "SELECT MAX(battery_pct), (SELECT battery_pct FROM telemetry WHERE device_id=?1 AND battery_pct IS NOT NULL ORDER BY at DESC, rowid DESC LIMIT 1) \
             FROM telemetry WHERE device_id=?1 AND at>=?2 AND battery_pct IS NOT NULL",
            params![device_id, t - 6 * 3600],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    match row {
        Some((Some(max), Some(last))) => last <= 50.0 || max - last >= 10.0,
        _ => false,
    }
}

/// What a panel with our firmware gets when it asks, holding the picture `has` (#52). Without
/// mains power exactly `show`. Powered: it looks again within a minute; a page that only
/// changed its content waits until `redraw_minutes` have passed since the last new picture. A
/// new page or photo, and the first picture after its pages were saved, go out at once.
pub fn answer(sc: &Sched, paths: &Paths, device_id: &str, panel: &Hung, t: i64, has: Option<&str>) -> Result<Shown> {
    let cfg = config(sc.db, device_id);
    let mut shown = match recipe(sc, device_id, panel, t, !cfg.powered, has) {
        Some(on) => on,
        None => show(sc, paths, device_id, panel, t)?,
    };
    if !cfg.powered || !panel.panel.firmware {
        return Ok(shown);
    }
    if on_battery(sc.db, device_id, t) {
        let today = sc.date_of(t).to_string();
        let warned = format!("panel.battery_warned.{device_id}");
        if sc.db.get_kv(&warned).as_deref() != Some(today.as_str()) {
            let _ = sc.db.set_kv(&warned, &today);
            sc.db.event(
                "warning",
                &trh!(
                    "Panel {device_id} is set to mains power but its battery is running down: it gets the normal times until it charges again.",
                    "Panel {device_id} steht auf Dauerstrom, aber sein Akku leert sich: Es bekommt die normalen Zeiten, bis es wieder lädt."
                ),
                Some(device_id),
            );
        }
        // and not more often than on battery: repeats may have been set shorter while powered
        shown.wake_at = shown.wake_at.max(t + panel.panel.inks.min_every as i64 * 60);
        return Ok(shown);
    }
    shown.wake_at = shown.wake_at.min(t + LOOK);
    let Some(key) = shown.frame.as_ref().map(|f| f.key.clone()) else { return Ok(shown) };
    if has == Some(key.as_str()) {
        return Ok(shown);
    }
    let gap = cfg.redraw_minutes.unwrap_or(panel.panel.inks.min_every) as i64 * 60;
    let last = sc.db.get_kv(&drawn_key(device_id)).and_then(|v| v.split_once(' ').and_then(|(at, slot)| Some((at.parse::<i64>().ok()?, slot.to_string()))));
    if let Some((at, slot)) = last {
        // a clock that went back must not hold the panel for longer than one gap
        let at = at.min(t);
        if has.is_some() && slot == shown.slot && t - at < gap {
            shown.held = true;
            shown.wake_at = shown.wake_at.min(at + gap);
            return Ok(shown);
        }
    }
    let _ = sc.db.set_kv(&drawn_key(device_id), &format!("{t} {}", shown.slot));
    Ok(shown)
}

/// The photo a panel with its own schedule shows at `ts`: chosen once, then kept.
fn own_photo(sc: &Sched, device_id: &str, ts: i64, store: bool) -> Option<Photo> {
    let kept: Option<i64> = sc.db.conn().query_row("SELECT photo_id FROM panel_slots WHERE device_id=? AND ts=?", params![device_id, ts], |r| r.get(0)).optional().ok().flatten();
    if let Some(p) = kept.and_then(|id| sc.db.photo(id)).filter(|p| p.deleted_at.is_none()) {
        return Some(p);
    }
    // not the one from before, where there is a choice
    let last: Option<i64> =
        sc.db.conn().query_row("SELECT photo_id FROM panel_slots WHERE device_id=? AND ts<? ORDER BY ts DESC LIMIT 1", params![device_id, ts], |r| r.get(0)).optional().ok().flatten();
    let p = sc.choose(ts, &last.into_iter().collect::<Vec<_>>()).or_else(|| sc.choose(ts, &[]))?;
    if store {
        let c = sc.db.conn();
        let _ = c.execute("INSERT OR REPLACE INTO panel_slots(device_id, ts, photo_id) VALUES(?,?,?)", params![device_id, ts, p.id]);
        let _ = c.execute("DELETE FROM panel_slots WHERE ts < ?", [now() - 30 * 86400]);
    }
    Some(p)
}

/// The panel's battery for a board's footer, in steps of ten so that it rarely repaints.
fn battery_line(db: &Db, device_id: &str) -> String {
    let pct: Option<f64> =
        db.conn().query_row("SELECT battery_pct FROM telemetry WHERE device_id=? AND battery_pct IS NOT NULL ORDER BY at DESC LIMIT 1", [device_id], |r| r.get(0)).optional().ok().flatten();
    match pct.map(|p| ((p / 10.0).round() * 10.0) as i64) {
        Some(p) => trh!("Battery {p} %", "Akku {p} %"),
        None => String::new(),
    }
}

fn sha(bytes: &[u8]) -> String {
    sha1_smol::Sha1::from(bytes).digest().to_string()[..16].to_string()
}

/// Draws a page; `photo` names the picture of a photo page. `None` when it is a photo page and
/// there is no picture.
fn render_page(sc: &Sched, paths: &Paths, device_id: &str, panel: &Hung, page: &Page, photo: &dyn Fn() -> Option<Photo>) -> Result<Option<Frame>> {
    let t = now();
    // the server's own tiles cost a look at the sources: only when the page asks for one
    let all: Vec<Tile> = if page.tiles.iter().any(|k| k.starts_with(tiles::BUILT_IN)) { tiles::all(sc) } else { tiles::list(sc.db, false) };
    let slots: Vec<Slot> = page.tiles.iter().map(|k| Slot { key: k, tile: all.iter().find(|t| &t.key == k) }).collect();
    if page.kind == "board" {
        let footer = battery_line(sc.db, device_id);
        let img = board::scaled(panel.w(), panel.h(), panel.panel.scale, |w, h| board::draw_page(w, h, &panel.panel.inks.look(), &page.title, &slots, &footer, t, sc.tz, page.lead));
        let bytes = panel.pack(&panel.panel.inks.quantize(&img, panel.panel.inks.pure, false));
        return Ok(Some(Frame { key: format!("b{}-{}", board::VERSION, sha(&bytes)), bytes, bits: panel.panel.inks.bits }));
    }
    // a strip of tiles stays in the plain inks: black and white are the same index in every set
    let (tile_inks, panel) = (panel.panel.inks, &panel.for_photos());
    let bits = panel.panel.inks.bits;
    let Some(photo) = photo() else { return Ok(None) };
    if slots.is_empty() {
        let key = sc.ensure_small_render(paths, &photo, panel)?;
        let bytes = std::fs::read(paths.renders.join(format!("{key}.bin")))?;
        return Ok(Some(Frame { key, bytes, bits }));
    }
    // photo above, strip below: the strip is drawn on its own and laid over the dithered photo
    let (w, h) = (panel.w(), panel.h());
    let inks = panel.panel.inks;
    let s = panel.panel.scale.max(1);
    let mut strip_h = 0;
    let band = board::scaled(w, h, s, |w, h| {
        let mut band = RgbImage::from_pixel(w, h, image::Rgb(tile_inks.pure[1]));
        strip_h = board::strip(&mut band, &tile_inks.look(), &slots, t) * s;
        band
    });
    let band = tile_inks.quantize(&band, tile_inks.pure, false);
    let key = format!("{}-{}-s{}-{}", sc.render_key(&photo), panel.key(), board::VERSION, sha(band.as_raw()));
    let file = paths.renders.join(format!("{key}.bin"));
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok(Some(Frame { key, bytes, bits }));
    }
    let (photo_h, upright) = (h - strip_h, panel.portrait());
    let top = panel.panel.canvas(&paths.original(&photo), photo.crop_for(upright), photo.fit_for(upright), w, photo_h, &sc.s.display, &sc.s.tone)?;
    let top = inks.quantize(&top, sc.s.tone.measured_for(inks), sc.s.tone.dither != "none");
    let idx = GrayImage::from_fn(w, h, |x, y| if y < photo_h { *top.get_pixel(x, y) } else { *band.get_pixel(x, y) });
    let bytes = panel.pack(&idx);
    std::fs::write(&file, &bytes)?;
    Ok(Some(Frame { key, bytes, bits }))
}

/// The recipe while one is on this panel (`recipes.rs`): it comes before every page.
fn recipe(sc: &Sched, device_id: &str, panel: &Hung, t: i64, button: bool, has: Option<&str>) -> Option<Shown> {
    let (s, frame) = crate::recipes::small_frame(sc.db, device_id, panel, t, button && panel.panel.firmware, has)?;
    Some(Shown { wake_at: s.until, frame: Some(frame), slot: format!("recipe:{}", s.since), held: false })
}

/// What the panel gets when it asks now, and when it should ask again.
pub fn show(sc: &Sched, paths: &Paths, device_id: &str, panel: &Hung, t: i64) -> Result<Shown> {
    if let Some(on) = recipe(sc, device_id, panel, t, false, None) {
        return Ok(on);
    }
    let cfg = config(sc.db, device_id);
    if cfg.own() {
        let (current, next) = cfg.plan(sc.tz, t);
        let wake_at = next.unwrap_or(t + 86_400);
        let frame = match current.and_then(|(ts, name)| cfg.pages.get(name).map(|p| (ts, p))) {
            Some((ts, page)) => render_page(sc, paths, device_id, panel, page, &|| own_photo(sc, device_id, ts, true))?,
            None => None,
        };
        let slot = current.map(|(ts, name)| format!("{ts}:{name}")).unwrap_or_default();
        return Ok(Shown { wake_at, frame, slot, held: false });
    }
    // like the frame: its times and, on a photo page, the slot's photo
    let wake_at = sc.next_wake(t);
    let slot = sc.frame_slot(t);
    let shown = std::cell::RefCell::new(None);
    let frame = render_page(sc, paths, device_id, panel, &cfg.mirror, &|| {
        let slot = slot.as_ref()?;
        let photo = sc.photo_for(slot, true).map(|p| sc.fresh_webcam(paths, slot, p))?;
        *shown.borrow_mut() = Some(photo.clone());
        Some(photo)
    })?;
    let photo = shown.into_inner();
    let key = format!("{}:{}", slot.as_ref().map_or("", |s| s.key.as_str()), photo.as_ref().map_or(0, |p| p.id));
    if let (Some(slot), Some(photo)) = (&slot, photo) {
        sc.mark_served(slot, &photo);
    }
    Ok(Shown { wake_at, frame, slot: key, held: false })
}

/// How a frame will roughly look on the glass, as a PNG.
fn simulated(sc: &Sched, panel: &Hung, frame: &Frame) -> Result<Vec<u8>> {
    let greyer = panel.for_photos();
    let panel = if frame.bits == greyer.panel.inks.bits { &greyer } else { panel };
    let sim = render::simulate(&panel.unpack(&frame.bytes), sc.s.tone.measured_for(panel.panel.inks), panel.w().max(panel.h()));
    let mut out = std::io::Cursor::new(Vec::new());
    sim.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// A preview of one of the panel's pages (by name, or as given), or of what it shows now.
/// Nothing is stored: looking does not change what the panel will get.
pub fn preview(sc: &Sched, paths: &Paths, device_id: &str, panel: &Hung, page: Option<&Page>, name: Option<&str>) -> Result<Option<Vec<u8>>> {
    let t = now();
    let cfg = config(sc.db, device_id);
    let named = name.and_then(|n| cfg.pages.get(n));
    if name.is_some() && named.is_none() {
        anyhow::bail!("there is no page '{}'", name.unwrap_or_default());
    }
    let framed = || sc.frame_slot(t).and_then(|slot| sc.photo_for(&slot, false));
    let frame = match page.or(named) {
        // a draft of the mirror page shows the frame's photo, as the panel will
        Some(page) if !cfg.own() => render_page(sc, paths, device_id, panel, page, &|| framed().or_else(|| own_photo(sc, device_id, t, false)))?,
        Some(page) => render_page(sc, paths, device_id, panel, page, &|| own_photo(sc, device_id, t, false))?,
        None if cfg.own() => match cfg.plan(sc.tz, t).0.and_then(|(ts, n)| cfg.pages.get(n).map(|p| (ts, p))) {
            Some((ts, page)) => render_page(sc, paths, device_id, panel, page, &|| own_photo(sc, device_id, ts, false))?,
            None => None,
        },
        None => render_page(sc, paths, device_id, panel, &cfg.mirror, &framed)?,
    };
    frame.map(|f| simulated(sc, panel, &f)).transpose()
}

/// A recipe's first page as this small panel will show it.
pub fn recipe_preview(sc: &Sched, device_id: &str, panel: &Hung, r: &crate::recipes::Recipe, page: usize) -> Result<Vec<u8>> {
    let turns = panel.panel.firmware && !config(sc.db, device_id).powered;
    simulated(sc, panel, &crate::recipes::small(panel, r, page, turns).0)
}

/// One tile alone on a board, to see how it will look.
pub fn tile_preview(sc: &Sched, panel: &Hung, tile: &Tile) -> Result<Vec<u8>> {
    let img = board::scaled(panel.w(), panel.h(), panel.panel.scale, |w, h| board::draw(w, h, &panel.panel.inks.look(), "", &[Slot { key: &tile.key, tile: Some(tile) }], "", now(), sc.tz));
    let bytes = panel.pack(&panel.panel.inks.quantize(&img, panel.panel.inks.pure, false));
    simulated(sc, panel, &Frame { key: String::new(), bytes, bits: panel.panel.inks.bits })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TZ: Tz = chrono_tz::Europe::Berlin;

    fn at(text: &str) -> i64 {
        let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        TZ.from_local_datetime(&local).unwrap().timestamp()
    }

    fn desk() -> PanelConfig {
        serde_json::from_value(serde_json::json!({
            "mode": "own",
            "pages": {
                "work": { "kind": "board", "title": "Work", "tiles": ["work.open", "work.build"] },
                "evening": { "kind": "photo" },
            },
            "schedule": [
                { "days": ["Mon", "tue", "wed", "thu", "fri"], "from": "08:00", "until": "17:00", "every_minutes": 30, "page": "work" },
                { "from": "19:00", "page": "evening" },
            ],
        }))
        .unwrap()
    }

    #[test]
    fn schedule_names_the_page_for_every_moment() {
        let mut cfg = desk();
        cfg.validate(5, 3).unwrap();
        // 2026-12-23 is a Wednesday
        let (cur, next) = cfg.plan(TZ, at("2026-12-23 08:10"));
        assert_eq!((cur, next), (Some((at("2026-12-23 08:00"), "work")), Some(at("2026-12-23 08:30"))));
        let (cur, next) = cfg.plan(TZ, at("2026-12-23 17:20"));
        assert_eq!((cur.unwrap().1, next), ("work", Some(at("2026-12-23 19:00"))));
        let (cur, next) = cfg.plan(TZ, at("2026-12-23 23:00"));
        assert_eq!((cur.unwrap().1, next), ("evening", Some(at("2026-12-24 08:00"))));
        // Saturday: only the evening photo, the board is back on Monday
        let (cur, next) = cfg.plan(TZ, at("2026-12-26 20:00"));
        assert_eq!((cur, next), (Some((at("2026-12-26 19:00"), "evening")), Some(at("2026-12-27 19:00"))));
    }

    #[test]
    fn a_newer_config_still_reads() {
        // a field this version does not know is ignored, so a save here keeps the pages
        let c: PanelConfig = serde_json::from_str(r#"{"mode":"own","pages":{"a":{"kind":"board"}},"schedule":[],"from_the_future":1}"#).unwrap();
        assert_eq!(c.pages.len(), 1);
        let mut c = c;
        c.redraw_minutes = Some(1441);
        assert!(c.validate(5, 3).is_err());
    }

    #[test]
    fn config_is_checked() {
        let bad = |change: fn(&mut PanelConfig)| {
            let mut c = desk();
            change(&mut c);
            c.validate(5, 3).is_err()
        };
        assert!(bad(|c| c.mode = "sometimes".into()));
        assert!(bad(|c| c.schedule[0].page = "nowhere".into()));
        assert!(bad(|c| c.schedule[0].every_minutes = Some(1)));
        assert!(bad(|c| c.schedule[0].until = None));
        assert!(bad(|c| c.schedule[1].from = "25:00".into()));
        assert!(bad(|c| c.schedule[0].days.push("someday".into())));
        assert!(bad(|c| c.pages.get_mut("evening").unwrap().tiles = vec!["a".into(); 4]));
        assert!(bad(|c| c.pages.get_mut("work").unwrap().kind = "collage".into()));
        assert!(bad(|c| c.schedule.clear()));
        // unknown fields are ignored (a newer server may have stored them), the rest is still checked
        assert!(serde_json::from_value::<PanelConfig>(serde_json::json!({ "moed": "own" })).is_ok());
        assert!(bad(|c| c.mirror.kind = "collage".into()));
        assert!(bad(|c| c.mirror.tiles = vec!["a".into(); 4]));
        // a panel nobody configured mirrors the frame and shows its photo
        assert!(!PanelConfig::default().own());
        let mut old: PanelConfig = serde_json::from_value(serde_json::json!({ "mode": "mirror" })).unwrap();
        old.validate(5, 3).unwrap();
        assert_eq!((old.mirror.kind.as_str(), old.mirror.tiles.len()), ("photo", 0));
    }
}
