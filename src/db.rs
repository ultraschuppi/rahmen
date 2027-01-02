//! SQLite storage: photos, the programme (slots), occasions, panels, telemetry and the log.
//! One connection behind a mutex: traffic is a phone or two and a panel twice a day.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use crate::settings::Settings;

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS photos (
    id            INTEGER PRIMARY KEY,
    sha1          TEXT UNIQUE NOT NULL,
    filename      TEXT NOT NULL,
    stored        TEXT NOT NULL,
    source        TEXT NOT NULL,
    added_by      TEXT,
    width         INTEGER NOT NULL,
    height        INTEGER NOT NULL,
    taken_at      TEXT,
    added_at      INTEGER NOT NULL,
    enabled       INTEGER NOT NULL DEFAULT 1,
    favorite      INTEGER NOT NULL DEFAULT 0,
    crop_portrait  TEXT,
    crop_landscape TEXT,
    fit_portrait   TEXT NOT NULL DEFAULT 'auto',
    fit_landscape  TEXT NOT NULL DEFAULT 'auto',
    rev           INTEGER NOT NULL DEFAULT 0,
    show_count    INTEGER NOT NULL DEFAULT 0,
    last_shown_at INTEGER,
    deleted_at    INTEGER
);
CREATE TABLE IF NOT EXISTS slots (
    slot_key    TEXT PRIMARY KEY,
    slot_ts     INTEGER NOT NULL,
    photo_id    INTEGER,
    chosen_at   INTEGER NOT NULL,
    pinned      INTEGER NOT NULL DEFAULT 0,
    occasion_id INTEGER,
    served_at   INTEGER
);
CREATE TABLE IF NOT EXISTS occasions (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    month     INTEGER NOT NULL,
    day       INTEGER NOT NULL,
    year      INTEGER,
    photo_id  INTEGER,
    text      TEXT NOT NULL DEFAULT '',
    enabled   INTEGER NOT NULL DEFAULT 1
);
CREATE TABLE IF NOT EXISTS devices (
    device_id  TEXT PRIMARY KEY,
    mac        TEXT,
    name       TEXT,
    kind       TEXT,
    fw_version TEXT,
    approved   INTEGER NOT NULL DEFAULT 0,
    token      TEXT,
    first_seen INTEGER,
    last_seen  INTEGER,
    ip         TEXT,
    next_wake  INTEGER
);
CREATE TABLE IF NOT EXISTS telemetry (
    id          INTEGER PRIMARY KEY,
    device_id   TEXT NOT NULL,
    at          INTEGER NOT NULL,
    battery_pct REAL,
    charging    INTEGER,
    rssi        REAL
);
CREATE TABLE IF NOT EXISTS events (
    id        INTEGER PRIMARY KEY,
    at        INTEGER NOT NULL,
    device_id TEXT,
    level     TEXT NOT NULL,
    msg       TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS cutouts (
    id         INTEGER PRIMARY KEY,
    photo_id   INTEGER NOT NULL,
    format     TEXT NOT NULL,
    x          REAL NOT NULL,
    y          REAL NOT NULL,
    w          REAL NOT NULL,
    h          REAL NOT NULL,
    score      REAL NOT NULL DEFAULT 0,
    suitable   INTEGER NOT NULL DEFAULT 1,
    source     TEXT NOT NULL DEFAULT 'auto',
    chosen     INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_cutouts_photo ON cutouts(photo_id);
CREATE TABLE IF NOT EXISTS info_cache (
    source     TEXT NOT NULL,
    key        TEXT NOT NULL,
    fetched_at INTEGER NOT NULL,
    ok_at      INTEGER,
    error      TEXT,
    json       TEXT,
    PRIMARY KEY(source, key)
);
CREATE INDEX IF NOT EXISTS idx_telemetry_at ON telemetry(at);
CREATE INDEX IF NOT EXISTS idx_events_at ON events(at);
CREATE INDEX IF NOT EXISTS idx_slots_ts ON slots(slot_ts);
"#;

pub struct Db(Mutex<Connection>);

#[derive(Clone, Debug, Serialize)]
pub struct Photo {
    pub id: i64,
    pub sha1: String,
    pub filename: String,
    pub stored: String,
    pub source: String,
    pub added_by: Option<String>,
    pub width: i64,
    pub height: i64,
    pub taken_at: Option<String>,
    pub added_at: i64,
    pub enabled: bool,
    pub favorite: bool,
    pub crop_portrait: Option<Crop>,
    pub crop_landscape: Option<Crop>,
    pub fit_portrait: String,
    pub fit_landscape: String,
    pub rev: i64,
    pub show_count: i64,
    pub last_shown_at: Option<i64>,
    pub deleted_at: Option<i64>,
    /// cutout suggestions were looked at (or the photo predates them)
    pub reviewed: bool,
    /// Set for a webcam: its address and when it comes up (`webcam.rs`).
    pub webcam: Option<crate::webcam::Webcam>,
    /// Degrees the photo is turned clockwise to stand straight (`straighten.rs`).
    pub tilt: f32,
}

/// A crop in the coordinates of the photo upright and straightened, as shares of its width and height.
#[derive(Clone, Copy, Debug, Serialize, serde::Deserialize, PartialEq)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Photo {
    fn from_row(r: &Row) -> rusqlite::Result<Photo> {
        let crop = |s: Option<String>| s.and_then(|s| serde_json::from_str(&s).ok());
        Ok(Photo {
            id: r.get("id")?,
            sha1: r.get("sha1")?,
            filename: r.get("filename")?,
            stored: r.get("stored")?,
            source: r.get("source")?,
            added_by: r.get("added_by")?,
            width: r.get("width")?,
            height: r.get("height")?,
            taken_at: r.get("taken_at")?,
            added_at: r.get("added_at")?,
            enabled: r.get::<_, i64>("enabled")? != 0,
            favorite: r.get::<_, i64>("favorite")? != 0,
            crop_portrait: crop(r.get("crop_portrait")?),
            crop_landscape: crop(r.get("crop_landscape")?),
            fit_portrait: r.get("fit_portrait")?,
            fit_landscape: r.get("fit_landscape")?,
            rev: r.get("rev")?,
            show_count: r.get("show_count")?,
            last_shown_at: r.get("last_shown_at")?,
            deleted_at: r.get("deleted_at")?,
            reviewed: r.get::<_, i64>("reviewed").unwrap_or(1) != 0,
            webcam: r.get::<_, Option<String>>("webcam").ok().flatten().and_then(|s| serde_json::from_str(&s).ok()),
            tilt: r.get("tilt")?,
        })
    }
    pub fn crop_for(&self, portrait: bool) -> Option<Crop> {
        if portrait { self.crop_portrait } else { self.crop_landscape }
    }
    pub fn fit_for(&self, portrait: bool) -> &str {
        if portrait { &self.fit_portrait } else { &self.fit_landscape }
    }
    pub fn in_pool(&self) -> bool {
        self.enabled && self.deleted_at.is_none()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SlotRow {
    pub slot_key: String,
    pub slot_ts: i64,
    pub photo_id: Option<i64>,
    pub pinned: bool,
    pub occasion_id: Option<i64>,
    pub served_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, serde::Deserialize)]
pub struct Occasion {
    #[serde(default)]
    pub id: i64,
    pub name: String,
    pub month: u32,
    pub day: u32,
    /// Set for a one-off date; None repeats every year.
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub photo_id: Option<i64>,
    #[serde(default)]
    pub text: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Serialize)]
pub struct Device {
    pub device_id: String,
    pub mac: Option<String>,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub fw_version: Option<String>,
    pub approved: bool,
    #[serde(skip)]
    pub token: Option<String>,
    /// A small panel got its token; it is not handed out a second time (`device.rs`).
    #[serde(skip)]
    pub token_given: bool,
    /// When a connected small panel last asked for a token it already got: it lost it, or
    /// something else uses its name. Somebody has to connect it again.
    pub asks_again: Option<i64>,
    pub first_seen: Option<i64>,
    pub last_seen: Option<i64>,
    pub ip: Option<String>,
    pub next_wake: Option<i64>,
    /// How this device hangs (one of `settings::MOUNTS`), once somebody said so for it.
    pub mount: Option<String>,
    /// The most bits per pixel a small panel's firmware takes, as it said with its last frame request.
    #[serde(skip)]
    pub bits: Option<u8>,
}

/// How long after its planned wake a frame may stay silent before we call it missing.
pub const WAKE_GRACE: i64 = 20 * 60;

impl Device {
    /// True when the frame's planned wake is well past and it has not reported since.
    pub fn missed_wake(&self, now: i64) -> bool {
        match self.next_wake {
            Some(w) => now > w + WAKE_GRACE && self.last_seen.unwrap_or(0) < w,
            None => false,
        }
    }

    pub fn small(&self) -> bool {
        crate::panels::small(self.kind.as_deref()).is_some()
    }

    /// How the device hangs: what was set for it; else a frame hangs as the household's
    /// setting says, and a small panel lies as it was built, in landscape.
    pub fn hangs(&self, household: &str) -> String {
        match &self.mount {
            Some(m) if crate::settings::MOUNTS.contains(&m.as_str()) => m.clone(),
            _ if self.small() => crate::panels::small(self.kind.as_deref()).map_or("landscape", |p| p.natural()).into(),
            _ => household.to_string(),
        }
    }

    fn from_row(r: &Row) -> rusqlite::Result<Device> {
        Ok(Device {
            device_id: r.get("device_id")?,
            mac: r.get("mac")?,
            name: r.get("name")?,
            kind: r.get("kind")?,
            fw_version: r.get("fw_version")?,
            approved: r.get::<_, i64>("approved")? != 0,
            token: r.get("token")?,
            token_given: r.get::<_, i64>("token_given")? != 0,
            asks_again: r.get("asks_again")?,
            first_seen: r.get("first_seen")?,
            last_seen: r.get("last_seen")?,
            ip: r.get("ip")?,
            next_wake: r.get("next_wake")?,
            mount: r.get("mount")?,
            bits: r.get("bits")?,
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub at: i64,
    pub device_id: Option<String>,
    pub level: String,
    pub msg: String,
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A frame that has not reported for this long no longer counts as in use.
pub const IN_USE: i64 = 14 * 86400;

/// The main frame among `devices`: of the approved large frames seen within `IN_USE`, the
/// one seen first; when all have been silent longer (an old pairing must not take over
/// from the frame on the wall), the one seen last.
fn main_of(devices: Vec<Device>, now: i64) -> Option<Device> {
    let large: Vec<Device> = devices.into_iter().filter(|d| d.approved && !d.small()).collect();
    let seen = |d: &Device| d.last_seen.unwrap_or(0);
    if large.iter().any(|d| seen(d) > now - IN_USE) {
        large.into_iter().filter(|d| seen(d) > now - IN_USE).min_by_key(|d| (d.first_seen.unwrap_or(i64::MAX), d.device_id.clone()))
    } else {
        large.into_iter().max_by_key(|d| (seen(d), std::cmp::Reverse(d.device_id.clone())))
    }
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(10))?;
        c.execute_batch(SCHEMA)?;
        c.execute_batch(crate::auth::SCHEMA)?;
        c.execute_batch(crate::tiles::SCHEMA)?;
        c.execute_batch(crate::tokens::SCHEMA)?;
        c.execute_batch(crate::pages::SCHEMA)?;
        c.execute_batch(crate::recipes::SCHEMA)?;
        c.execute_batch(crate::oauth::SCHEMA)?;
        // columns added after the first release
        let has = c.prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name='reviewed'")?.exists([])?;
        if !has {
            // photos from before the cutout review count as reviewed: nobody waits for them
            c.execute_batch("ALTER TABLE photos ADD COLUMN reviewed INTEGER NOT NULL DEFAULT 1;")?;
        }
        if !c.prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name='webcam'")?.exists([])? {
            c.execute_batch("ALTER TABLE photos ADD COLUMN webcam TEXT;")?;
        }
        if !c.prepare("SELECT 1 FROM pragma_table_info('photos') WHERE name='tilt'")?.exists([])? {
            c.execute_batch("ALTER TABLE photos ADD COLUMN tilt REAL NOT NULL DEFAULT 0;")?;
        }
        if !c.prepare("SELECT 1 FROM pragma_table_info('devices') WHERE name='token_given'")?.exists([])? {
            // small panels that are connected have their token already
            c.execute_batch(
                "ALTER TABLE devices ADD COLUMN token_given INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE devices ADD COLUMN asks_again INTEGER;
                 UPDATE devices SET token_given=1 WHERE approved=1 AND token IS NOT NULL AND token<>'';",
            )?;
        }
        if !c.prepare("SELECT 1 FROM pragma_table_info('devices') WHERE name='mount'")?.exists([])? {
            c.execute_batch("ALTER TABLE devices ADD COLUMN mount TEXT;")?;
        }
        if !c.prepare("SELECT 1 FROM pragma_table_info('devices') WHERE name='bits'")?.exists([])? {
            c.execute_batch("ALTER TABLE devices ADD COLUMN bits INTEGER;")?;
        }
        Ok(Db(Mutex::new(c)))
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    // -- settings ----------------------------------------------------------
    pub fn settings(&self) -> Settings {
        let c = self.conn();
        let v: Option<String> = c
            .query_row("SELECT value FROM settings WHERE key='settings'", [], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        let mut s: Settings = v.map(|v| Settings::read(&v).0).unwrap_or_default();
        s.migrate();
        crate::i18n::set_household(&s.language);
        s
    }
    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        let text = s.to_text().map_err(|lost| anyhow::anyhow!("settings that cannot be stored: {}", lost.join(", ")))?;
        crate::i18n::set_household(&s.language);
        // this save is about to replace something that could not be read: keep it as it was
        if let Some(old) = self.get_kv("settings") {
            let lost = Settings::read(&old).1.join(", ");
            if !lost.is_empty() {
                self.set_kv("settings.unreadable", &old)?;
                self.event("warn", &trh!("Stored settings could not be read and are at their defaults: {lost}", "Gespeicherte Einstellungen waren nicht lesbar und stehen auf Standard: {lost}"), None);
            }
        }
        self.set_kv("settings", &text)
    }
    pub fn get_kv(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }
    pub fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // -- photos ------------------------------------------------------------
    pub fn photo(&self, id: i64) -> Option<Photo> {
        self.conn().query_row("SELECT * FROM photos WHERE id=?", [id], Photo::from_row).optional().ok().flatten()
    }
    pub fn photos(&self, where_: &str) -> Vec<Photo> {
        let c = self.conn();
        let sql = format!("SELECT * FROM photos WHERE {where_} ORDER BY COALESCE(taken_at, '') DESC, id DESC");
        let mut st = match c.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        st.query_map([], Photo::from_row).map(|it| it.flatten().collect()).unwrap_or_default()
    }
    pub fn pool(&self) -> Vec<Photo> {
        self.photos("enabled=1 AND deleted_at IS NULL")
    }

    // -- cutouts -----------------------------------------------------------
    pub fn cutouts(&self, photo_id: i64) -> Vec<crate::cutout::Cutout> {
        let c = self.conn();
        let Ok(mut st) = c.prepare(
            "SELECT id, photo_id, format, x, y, w, h, score, suitable, source, chosen FROM cutouts \
             WHERE photo_id=? ORDER BY chosen DESC, score DESC, id",
        ) else {
            return vec![];
        };
        st.query_map([photo_id], cutout_row).map(|it| it.flatten().collect()).unwrap_or_default()
    }
    pub fn cutout(&self, id: i64) -> Option<crate::cutout::Cutout> {
        self.conn()
            .query_row("SELECT id, photo_id, format, x, y, w, h, score, suitable, source, chosen FROM cutouts WHERE id=?", [id], cutout_row)
            .optional()
            .ok()
            .flatten()
    }

    // -- slots -------------------------------------------------------------
    pub fn slot(&self, key: &str) -> Option<SlotRow> {
        self.conn()
            .query_row(
                "SELECT slot_key, slot_ts, photo_id, pinned, occasion_id, served_at FROM slots WHERE slot_key=?",
                [key],
                |r| {
                    Ok(SlotRow {
                        slot_key: r.get(0)?,
                        slot_ts: r.get(1)?,
                        photo_id: r.get(2)?,
                        pinned: r.get::<_, i64>(3)? != 0,
                        occasion_id: r.get(4)?,
                        served_at: r.get(5)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn put_slot(&self, key: &str, ts: i64, photo_id: Option<i64>, pinned: bool, occasion_id: Option<i64>) {
        let _ = self.conn().execute(
            "INSERT INTO slots(slot_key, slot_ts, photo_id, chosen_at, pinned, occasion_id) VALUES(?,?,?,?,?,?) \
             ON CONFLICT(slot_key) DO UPDATE SET photo_id=excluded.photo_id, chosen_at=excluded.chosen_at, \
             pinned=excluded.pinned, occasion_id=excluded.occasion_id",
            params![key, ts, photo_id, now(), pinned as i64, occasion_id],
        );
    }
    /// Forgets the photos chosen ahead for future slots (not shown yet, not pinned), so they are
    /// chosen again: after the slot times change or when new photos join the pool.
    pub fn forget_planned_slots(&self) {
        let _ = self.conn().execute("DELETE FROM slots WHERE served_at IS NULL AND pinned=0 AND slot_ts > ?", [now()]);
    }
    /// Photo ids of slots in [from, to), newest first.
    pub fn slot_photos(&self, from: i64, to: i64, limit: i64) -> Vec<i64> {
        let c = self.conn();
        let mut st = c
            .prepare(
                "SELECT photo_id FROM slots WHERE slot_ts >= ? AND slot_ts < ? AND photo_id IS NOT NULL \
                 ORDER BY slot_ts DESC LIMIT ?",
            )
            .unwrap();
        st.query_map(params![from, to, limit], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    // -- occasions ---------------------------------------------------------
    pub fn occasions(&self) -> Vec<Occasion> {
        let c = self.conn();
        let mut st = c.prepare("SELECT id, name, month, day, year, photo_id, text, enabled FROM occasions ORDER BY month, day").unwrap();
        st.query_map([], |r| {
            Ok(Occasion {
                id: r.get(0)?,
                name: r.get(1)?,
                month: r.get(2)?,
                day: r.get(3)?,
                year: r.get(4)?,
                photo_id: r.get(5)?,
                text: r.get(6)?,
                enabled: r.get::<_, i64>(7)? != 0,
            })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }

    // -- devices -----------------------------------------------------------
    pub fn device(&self, id: &str) -> Option<Device> {
        self.conn().query_row("SELECT * FROM devices WHERE device_id=?", [id], Device::from_row).optional().ok().flatten()
    }
    /// The frame the web app's pages talk about: of the large ones in use, the one seen first.
    pub fn main_frame(&self) -> Option<Device> {
        main_of(self.devices(), now())
    }
    pub fn devices(&self) -> Vec<Device> {
        let c = self.conn();
        let mut st = c.prepare("SELECT * FROM devices ORDER BY approved DESC, last_seen DESC").unwrap();
        st.query_map([], Device::from_row).map(|it| it.flatten().collect()).unwrap_or_default()
    }

    // -- log ---------------------------------------------------------------
    pub fn event(&self, level: &str, msg: &str, device_id: Option<&str>) {
        tracing::info!(target: "rahmen", "{level}: {msg}");
        let c = self.conn();
        let _ = c.execute(
            "INSERT INTO events(at, device_id, level, msg) VALUES(?,?,?,?)",
            params![now(), device_id, level, msg],
        );
        let _ = c.execute("DELETE FROM events WHERE id <= (SELECT MAX(id) - 5000 FROM events)", []);
    }
    pub fn events(&self, limit: i64) -> Vec<Event> {
        let c = self.conn();
        let mut st = c.prepare("SELECT at, device_id, level, msg FROM events ORDER BY id DESC LIMIT ?").unwrap();
        st.query_map([limit], |r| Ok(Event { at: r.get(0)?, device_id: r.get(1)?, level: r.get(2)?, msg: r.get(3)? }))
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    }

    // -- information cache (weather, calendars, Untis) -----------------------
    pub fn cache_get(&self, source: &str, key: &str) -> Option<CacheRow> {
        self.conn()
            .query_row(
                "SELECT fetched_at, ok_at, error, json FROM info_cache WHERE source=? AND key=?",
                params![source, key],
                |r| Ok(CacheRow { source: source.into(), key: key.into(), fetched_at: r.get(0)?, ok_at: r.get(1)?, error: r.get(2)?, json: r.get(3)? }),
            )
            .optional()
            .ok()
            .flatten()
    }
    pub fn cache_all(&self, source: &str) -> Vec<CacheRow> {
        let c = self.conn();
        let mut st = c.prepare("SELECT key, fetched_at, ok_at, error, json FROM info_cache WHERE source=? ORDER BY key").unwrap();
        st.query_map([source], |r| {
            Ok(CacheRow { source: source.into(), key: r.get(0)?, fetched_at: r.get(1)?, ok_at: r.get(2)?, error: r.get(3)?, json: r.get(4)? })
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
    }
    /// A successful fetch: stores the data, clears the error.
    pub fn cache_put(&self, source: &str, key: &str, json: &str) {
        let t = now();
        let _ = self.conn().execute(
            "INSERT INTO info_cache(source, key, fetched_at, ok_at, error, json) VALUES(?,?,?,?,NULL,?)
             ON CONFLICT(source, key) DO UPDATE SET fetched_at=excluded.fetched_at, ok_at=excluded.ok_at, error=NULL, json=excluded.json",
            params![source, key, t, t, json],
        );
    }
    /// A failed fetch: keeps the last good data, notes the error.
    pub fn cache_fail(&self, source: &str, key: &str, error: &str) {
        let _ = self.conn().execute(
            "INSERT INTO info_cache(source, key, fetched_at, ok_at, error, json) VALUES(?,?,?,NULL,?,NULL)
             ON CONFLICT(source, key) DO UPDATE SET fetched_at=excluded.fetched_at, error=excluded.error",
            params![source, key, now(), error],
        );
    }
    /// Drops entries whose key is not in `keep` (a source that was removed in the settings).
    pub fn cache_retain(&self, source: &str, keep: &[String]) {
        for row in self.cache_all(source) {
            if !keep.contains(&row.key) {
                let _ = self.conn().execute("DELETE FROM info_cache WHERE source=? AND key=?", params![source, row.key]);
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CacheRow {
    pub source: String,
    pub key: String,
    pub fetched_at: i64,
    pub ok_at: Option<i64>,
    pub error: Option<String>,
    pub json: Option<String>,
}

fn cutout_row(r: &Row) -> rusqlite::Result<crate::cutout::Cutout> {
    Ok(crate::cutout::Cutout {
        id: r.get(0)?,
        photo_id: r.get(1)?,
        format: r.get(2)?,
        crop: Crop { x: r.get(3)?, y: r.get(4)?, w: r.get(5)?, h: r.get(6)? },
        score: r.get(7)?,
        suitable: r.get::<_, i64>(8)? != 0,
        source: r.get(9)?,
        chosen: r.get::<_, i64>(10)? != 0,
    })
}

#[cfg(test)]
mod wake_tests {
    use super::*;

    fn dev(last_seen: Option<i64>, next_wake: Option<i64>) -> Device {
        Device {
            device_id: "x".into(), mac: None, name: None, kind: None, fw_version: None, approved: true,
            token: None, token_given: false, asks_again: None, first_seen: None, last_seen, ip: None, next_wake, mount: None, bits: None,
        }
    }

    #[test]
    fn a_silent_frame_is_not_the_main_one() {
        let t = 100 * 86400;
        let frame = |id: &str, first: i64, last: i64| Device { device_id: id.into(), first_seen: Some(first), ..dev(Some(last), None) };
        let main = |v: Vec<Device>| main_of(v, t).map(|d| d.device_id);
        // an old pairing that no longer reports does not take over
        assert_eq!(main(vec![frame("old", 1, t - IN_USE - 1), frame("wall", 50, t - 60)]).as_deref(), Some("wall"));
        // of the frames in use, the one seen first
        assert_eq!(main(vec![frame("second", 50, t - 60), frame("first", 10, t - 3600)]).as_deref(), Some("first"));
        // all silent: the one seen last
        assert_eq!(main(vec![frame("old", 1, 5), frame("newer", 50, 500)]).as_deref(), Some("newer"));
        // small panels and frames not connected never
        let panel = Device { kind: Some("seeed_e1002".into()), ..frame("panel", 1, t) };
        let waiting = Device { approved: false, ..frame("waiting", 1, t) };
        assert_eq!(main(vec![panel, waiting]), None);
    }

    #[test]
    fn missed_wake_needs_grace_and_silence() {
        let w = 1_000_000;
        assert!(!dev(Some(w - 10), Some(w)).missed_wake(w + 60), "still within grace");
        assert!(dev(Some(w - 10), Some(w)).missed_wake(w + WAKE_GRACE + 1), "silent past grace");
        assert!(!dev(Some(w + 5), Some(w)).missed_wake(w + WAKE_GRACE + 1), "reported after the wake");
        assert!(!dev(None, None).missed_wake(w), "no wake planned");
    }
}
