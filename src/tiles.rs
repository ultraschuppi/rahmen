//! Tiles: small pieces of information a panel's page can show.
//!
//! A tile has a key (`work.open-prs`), a label and a kind the server knows how to draw: a number
//! with its course, a short list, a status, or a text. Tiles are filled from outside
//! (`tiles_set`, by a script, an agent or the web app); a few are made here from the household's
//! own sources (`rahmen.…`, read-only). A tile never draws itself: `board.rs` does that, the same
//! way for every sender.

use anyhow::Result;
use chrono::{Duration, NaiveDate, TimeZone};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db::{now, Db};
use crate::sched::Sched;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS tiles (
    key           TEXT PRIMARY KEY,
    label         TEXT NOT NULL,
    body          TEXT NOT NULL,
    day           TEXT NOT NULL DEFAULT '',
    updated       INTEGER NOT NULL,
    changed       INTEGER NOT NULL,
    valid_minutes INTEGER,
    owner         TEXT,
    deleted_at    INTEGER
);
"#;

/// Values a number tile keeps for its little chart.
const HISTORY: usize = 40;
/// What a list shows at most, and how long any text may be.
pub const MAX_LINES: usize = 8;
pub const MAX_TEXT: usize = 160;
/// Deleted tiles stay in the trash this long.
const TRASH_DAYS: i64 = 30;
/// Keys starting with this are made by the server from its own sources.
pub const BUILT_IN: &str = "rahmen.";

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Good {
    Up,
    Down,
    #[default]
    None,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Warning,
    Problem,
}

/// What a tile shows, by kind.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Body {
    Number {
        value: f64,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        good: Good,
        /// Oldest first, ending with `value`.
        #[serde(default)]
        history: Vec<f64>,
    },
    List {
        lines: Vec<String>,
    },
    Status {
        state: State,
        #[serde(default)]
        text: String,
    },
    Text {
        text: String,
    },
}

impl Body {
    pub fn kind(&self) -> &'static str {
        match self {
            Body::Number { .. } => "number",
            Body::List { .. } => "list",
            Body::Status { .. } => "status",
            Body::Text { .. } => "text",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Tile {
    pub key: String,
    pub label: String,
    #[serde(flatten)]
    pub body: Body,
    /// Unix time of the last delivery, and of the last one that changed what the tile shows.
    pub updated: i64,
    pub changed: i64,
    pub valid_minutes: Option<i64>,
    /// Name of the token that created it; none for tiles made in the web app or by the server.
    pub owner: Option<String>,
    pub deleted_at: Option<i64>,
    /// Day of the last history entry the store added itself.
    #[serde(skip)]
    day: String,
}

impl Tile {
    /// Whether the content should be shown as old.
    pub fn stale(&self, at: i64) -> bool {
        self.valid_minutes.is_some_and(|m| self.updated + m * 60 < at)
    }
    pub fn built_in(&self) -> bool {
        self.key.starts_with(BUILT_IN)
    }

    fn from_row(r: &Row) -> rusqlite::Result<Tile> {
        let body: String = r.get("body")?;
        Ok(Tile {
            key: r.get("key")?,
            label: r.get("label")?,
            body: serde_json::from_str(&body).unwrap_or(Body::Text { text: String::new() }),
            updated: r.get("updated")?,
            changed: r.get("changed")?,
            valid_minutes: r.get("valid_minutes")?,
            owner: r.get("owner")?,
            deleted_at: r.get("deleted_at")?,
            day: r.get("day")?,
        })
    }
}

/// What a sender gives for a tile. Flat on purpose: one small JSON object for every kind.
#[derive(Clone, Default, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// number | list | status | text. Needed when the tile is new.
    pub kind: Option<String>,
    pub label: Option<String>,
    // number
    pub value: Option<f64>,
    pub unit: Option<String>,
    pub good: Option<Good>,
    pub history: Option<Vec<f64>>,
    // list
    pub lines: Option<Vec<String>>,
    // status
    pub state: Option<State>,
    // status and text
    pub text: Option<String>,
    /// After this many minutes without a new delivery the tile shows its age. 0 = never.
    pub valid_minutes: Option<i64>,
}

/// The kinds and their fields, for senders that want to learn the format from the server.
pub fn kinds() -> Value {
    json!({
        "key": "1 to 64 of a-z, 0-9, '.', '_', '-'; keys starting with 'rahmen.' are the server's own",
        "common": {
            "kind": "needed when the tile is new",
            "label": "the tile's title; sticks once given",
            "valid_minutes": "after this long without a delivery the tile shows its age; 0 = never",
        },
        "kinds": {
            "number": {
                "value": "the number (needed, unless history is given: then its last entry)",
                "unit": "short, e.g. 'h' or '%'; sticks",
                "good": "up | down | none: which direction is good news; colours the change; sticks",
                "history": "recent values, oldest first, ending with the current one; without it the server keeps one value per day itself",
            },
            "list": { "lines": format!("up to {MAX_LINES} short lines") },
            "status": { "state": "ok | warning | problem", "text": "one line saying what is the matter" },
            "text": { "text": format!("up to {MAX_TEXT} characters") },
        },
        "notes": [
            "A delivery does not wake a panel: it shows at the panel's next wake-up.",
            "Delivering the same content again changes nothing on the panel.",
        ],
    })
}

pub fn valid_key(key: &str) -> bool {
    (1..=64).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
}

fn short(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Builds the new content from the delivery and what the tile held before.
fn merge(old: Option<&Tile>, i: &Input, today: &str) -> Result<Body, String> {
    let kind = i.kind.as_deref().or(old.map(|t| t.body.kind())).ok_or_else(|| tr!("A new tile needs its kind: number, list, status or text.", "Eine neue Kachel braucht ihre Art: number, list, status oder text."))?;
    // only what belongs to the same kind carries over
    let old = old.map(|t| (&t.body, t.day.as_str())).filter(|(b, _)| b.kind() == kind);
    match kind {
        "number" => {
            let (o_unit, o_good, o_hist, o_day) = match old {
                Some((Body::Number { unit, good, history, .. }, day)) => (unit.clone(), *good, history.clone(), day),
                _ => (String::new(), Good::None, vec![], ""),
            };
            let value = i.value.or_else(|| i.history.as_ref().and_then(|h| h.last().copied())).ok_or_else(|| tr!("A number needs a value.", "Eine Zahl braucht einen Wert."))?;
            if !value.is_finite() || i.history.iter().flatten().any(|v| !v.is_finite()) {
                return Err(tr!("Numbers must be finite.", "Zahlen müssen endlich sein."));
            }
            let mut history = match &i.history {
                Some(h) => {
                    let mut h = h.clone();
                    if h.last() != Some(&value) {
                        h.push(value);
                    }
                    h
                }
                // one entry per day: later deliveries of the same day replace it
                None => {
                    let mut h = o_hist;
                    if o_day == today {
                        h.pop();
                    }
                    h.push(value);
                    h
                }
            };
            history.drain(..history.len().saturating_sub(HISTORY));
            Ok(Body::Number { value, unit: i.unit.as_deref().map(|u| short(u, 8)).unwrap_or(o_unit), good: i.good.unwrap_or(o_good), history })
        }
        "list" => {
            let lines = i.lines.as_ref().ok_or_else(|| tr!("A list needs lines.", "Eine Liste braucht Zeilen."))?;
            Ok(Body::List { lines: lines.iter().map(|l| short(l, MAX_TEXT)).filter(|l| !l.is_empty()).take(MAX_LINES).collect() })
        }
        "status" => {
            let o_text = match old {
                Some((Body::Status { text, .. }, _)) => text.clone(),
                _ => String::new(),
            };
            let state = i.state.ok_or_else(|| tr!("A status needs its state: ok, warning or problem.", "Ein Status braucht seinen Zustand: ok, warning oder problem."))?;
            Ok(Body::Status { state, text: i.text.as_deref().map(|t| short(t, MAX_TEXT)).unwrap_or(o_text) })
        }
        "text" => Ok(Body::Text { text: short(i.text.as_deref().ok_or_else(|| tr!("A text tile needs its text.", "Eine Textkachel braucht ihren Text."))?, MAX_TEXT) }),
        other => Err(tr!("Unknown kind “{other}”: number, list, status or text.", "Unbekannte Art „{other}“: number, list, status oder text.")),
    }
}

/// A tile as a delivery would make it, without storing it: for previews.
pub fn draft(old: Option<&Tile>, key: &str, input: &Input, tz: chrono_tz::Tz) -> Result<Tile, String> {
    let t = now();
    let today = tz.timestamp_opt(t, 0).single().map(|d| d.date_naive().to_string()).unwrap_or_default();
    let body = merge(old, input, &today)?;
    let label = input.label.as_deref().map(|l| short(l, 60)).filter(|l| !l.is_empty()).or(old.map(|o| o.label.clone())).unwrap_or_else(|| key.to_string());
    Ok(own(key, label, body, t))
}

pub fn get(db: &Db, key: &str) -> Option<Tile> {
    db.conn().query_row("SELECT * FROM tiles WHERE key=?", [key], Tile::from_row).optional().ok().flatten()
}

/// Stored tiles, by key; the trash instead when asked for it.
pub fn list(db: &Db, trash: bool) -> Vec<Tile> {
    let c = db.conn();
    let sql = if trash { "SELECT * FROM tiles WHERE deleted_at IS NOT NULL ORDER BY key" } else { "SELECT * FROM tiles WHERE deleted_at IS NULL ORDER BY key" };
    let Ok(mut st) = c.prepare(sql) else { return vec![] };
    let rows = st.query_map([], Tile::from_row).map(|it| it.flatten().collect()).unwrap_or_default();
    rows
}

pub fn count_owned(db: &Db, owner: &str) -> i64 {
    db.conn().query_row("SELECT COUNT(*) FROM tiles WHERE owner=?", [owner], |r| r.get(0)).unwrap_or(0)
}

/// Creates or updates a tile. `owner` is noted when the tile is new.
pub fn set(db: &Db, key: &str, input: &Input, owner: Option<&str>, tz: chrono_tz::Tz) -> Result<Tile, String> {
    if !valid_key(key) {
        return Err(tr!("Name: 1 to 64 of a-z, 0-9, '.', '_', '-'.", "Name: 1 bis 64 Zeichen aus a-z, 0-9, '.', '_', '-'."));
    }
    if key.starts_with(BUILT_IN) {
        return Err(tr!("Names starting with “rahmen.” are the server’s own.", "Namen, die mit „rahmen.“ beginnen, gehören dem Server."));
    }
    let t = now();
    let today = tz.timestamp_opt(t, 0).single().map(|d| d.date_naive().to_string()).unwrap_or_default();
    // a deleted tile that is set again starts fresh
    let old = get(db, key).filter(|o| o.deleted_at.is_none());
    let body = merge(old.as_ref(), input, &today)?;
    let label = input.label.as_deref().map(|l| short(l, 60)).filter(|l| !l.is_empty()).or(old.as_ref().map(|o| o.label.clone())).unwrap_or_else(|| key.to_string());
    let valid = match input.valid_minutes {
        Some(m) if m <= 0 => None,
        Some(m) => Some(m.min(60 * 24 * 365)),
        None => old.as_ref().and_then(|o| o.valid_minutes),
    };
    let same = old.as_ref().is_some_and(|o| o.body == body && o.label == label);
    let changed = old.as_ref().filter(|_| same).map_or(t, |o| o.changed);
    let owner = old.as_ref().map(|o| o.owner.clone()).unwrap_or(owner.map(str::to_string));
    let text = serde_json::to_string(&body).map_err(|e| e.to_string())?;
    db.conn()
        .execute(
            "INSERT INTO tiles(key, label, body, day, updated, changed, valid_minutes, owner, deleted_at) VALUES(?,?,?,?,?,?,?,?,NULL) \
             ON CONFLICT(key) DO UPDATE SET label=excluded.label, body=excluded.body, day=excluded.day, updated=excluded.updated, \
             changed=excluded.changed, valid_minutes=excluded.valid_minutes, owner=excluded.owner, deleted_at=NULL",
            params![key, label, text, today, t, changed, valid, owner],
        )
        .map_err(|e| e.to_string())?;
    get(db, key).ok_or_else(|| "tile was not stored".to_string())
}

/// Moves a tile to the trash, or back.
pub fn trash(db: &Db, key: &str, deleted: bool) -> bool {
    let at = deleted.then(now);
    let cond = if deleted { "deleted_at IS NULL" } else { "deleted_at IS NOT NULL" };
    db.conn().execute(&format!("UPDATE tiles SET deleted_at=? WHERE key=? AND {cond}"), params![at, key]).unwrap_or(0) > 0
}

pub fn purge_trash(db: &Db) {
    let _ = db.conn().execute("DELETE FROM tiles WHERE deleted_at IS NOT NULL AND deleted_at < ?", [now() - TRASH_DAYS * 86400]);
}

// -- the server's own tiles ------------------------------------------------------------

fn own(key: &str, label: String, body: Body, changed: i64) -> Tile {
    Tile { key: key.into(), label, body, updated: changed, changed, valid_minutes: None, owner: None, deleted_at: None, day: String::new() }
}

/// Tiles made from the household's sources, as far as these are set up: the weather and the
/// appointments of today and tomorrow. Their time is the start of the day they speak of, so they
/// never look newer than they are.
pub fn built_in(sc: &Sched, date: NaiveDate) -> Vec<Tile> {
    let Some(d) = crate::sources::day_data(sc.db, &sc.s, date, false, false) else { return vec![] };
    let midnight = sc.tz.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map(|t| t.timestamp()).unwrap_or(0);
    let mut out = Vec::new();
    if sc.s.info.weather.configured() {
        let w = &d.weather;
        let text = if w.line.is_empty() { format!("{}°", w.temp) } else { format!("{}° · {}", w.temp, w.line) };
        out.push(own("rahmen.weather", trh!("Weather", "Wetter"), Body::Text { text }, midnight));
    }
    let events = |day: &crate::info::DayData| -> Vec<String> {
        day.events.iter().map(|e| if e.time.is_empty() { e.text.clone() } else { format!("{} {}", e.time, e.text) }).take(MAX_LINES).collect()
    };
    out.push(own("rahmen.today", trh!("Today", "Heute"), Body::List { lines: events(&d) }, midnight));
    if let Some(next) = d.tomorrow.as_deref() {
        out.push(own("rahmen.tomorrow", trh!("Tomorrow", "Morgen"), Body::List { lines: events(next) }, midnight + Duration::days(1).num_seconds()));
    }
    out
}

/// Every tile a page can show right now: the stored ones and the server's own.
pub fn all(sc: &Sched) -> Vec<Tile> {
    let mut tiles = list(sc.db, false);
    tiles.extend(built_in(sc, sc.date_of(now())));
    tiles
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        let dir = std::env::temp_dir().join(format!("rahmen-tiles-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        Db::open(&dir.join("rahmen.db")).unwrap()
    }
    const TZ: chrono_tz::Tz = chrono_tz::Europe::Berlin;

    fn input(json: Value) -> Input {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn number_keeps_label_unit_and_one_value_a_day() {
        let db = db();
        set(&db, "work.open", &input(json!({"kind": "number", "value": 12, "label": "Open", "unit": "h", "good": "down"})), Some("laptop"), TZ).unwrap();
        let t = set(&db, "work.open", &input(json!({"value": 15})), None, TZ).unwrap();
        assert_eq!((t.label.as_str(), t.owner.as_deref()), ("Open", Some("laptop")));
        assert_eq!(t.body, Body::Number { value: 15.0, unit: "h".into(), good: Good::Down, history: vec![15.0] });
        // yesterday's value stays when a new day begins
        db.conn().execute("UPDATE tiles SET day='2000-01-01'", []).unwrap();
        let t = set(&db, "work.open", &input(json!({"value": 9})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { ref history, .. } if history == &[15.0, 9.0]));
        // a sender's own history replaces it
        let t = set(&db, "work.open", &input(json!({"history": [1, 2, 3]})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { value, ref history, .. } if value == 3.0 && history.len() == 3));
    }

    #[test]
    fn changed_moves_only_with_the_content() {
        let db = db();
        set(&db, "a", &input(json!({"kind": "status", "state": "ok", "text": "all good"})), None, TZ).unwrap();
        db.conn().execute("UPDATE tiles SET changed=5, updated=5", []).unwrap();
        let t = set(&db, "a", &input(json!({"state": "ok"})), None, TZ).unwrap();
        assert!(t.changed == 5 && t.updated > 5);
        let t = set(&db, "a", &input(json!({"state": "problem", "text": "build fails"})), None, TZ).unwrap();
        assert!(t.changed > 5);
    }

    #[test]
    fn kinds_are_checked() {
        let db = db();
        assert!(set(&db, "Bad Key", &input(json!({"kind": "text", "text": "x"})), None, TZ).is_err());
        assert!(set(&db, "rahmen.weather", &input(json!({"kind": "text", "text": "x"})), None, TZ).is_err());
        assert!(set(&db, "a", &input(json!({"value": 1})), None, TZ).is_err(), "new tile without kind");
        assert!(set(&db, "a", &input(json!({"kind": "number"})), None, TZ).is_err());
        assert!(set(&db, "a", &input(json!({"kind": "list"})), None, TZ).is_err());
        assert!(serde_json::from_value::<Input>(json!({"valeu": 1})).is_err());
        let t = set(&db, "a", &input(json!({"kind": "list", "lines": ["one", "", "two"]})), None, TZ).unwrap();
        assert_eq!(t.body, Body::List { lines: vec!["one".into(), "two".into()] });
        // a tile may change its kind; nothing of the old kind is carried along
        let t = set(&db, "a", &input(json!({"kind": "number", "value": 4})), None, TZ).unwrap();
        assert_eq!(t.body.kind(), "number");
    }

    #[test]
    fn trash_and_age() {
        let db = db();
        let t = set(&db, "a", &input(json!({"kind": "text", "text": "hello", "valid_minutes": 10})), None, TZ).unwrap();
        assert!(!t.stale(t.updated + 9 * 60) && t.stale(t.updated + 11 * 60));
        assert!(trash(&db, "a", true) && !trash(&db, "a", true));
        assert!(list(&db, false).is_empty() && list(&db, true).len() == 1);
        assert!(trash(&db, "a", false) && list(&db, false).len() == 1);
    }
}

/// A tile for other modules' tests, without going through the database.
#[cfg(test)]
pub fn test_tile(v: Value, body: Body) -> Tile {
    Tile {
        key: v["key"].as_str().unwrap_or("k").into(),
        label: v["label"].as_str().unwrap_or("Label").into(),
        body,
        updated: v["updated"].as_i64().unwrap_or(0),
        changed: v["changed"].as_i64().unwrap_or(0),
        valid_minutes: v["valid_minutes"].as_i64(),
        owner: None,
        deleted_at: None,
        day: String::new(),
    }
}
