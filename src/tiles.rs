//! Tiles: small pieces of information a panel's page can show.
//!
//! A tile has a key (`work.open-prs`), a label and a kind the server knows how to draw: a number
//! with its course, a short list, a status, or a text. Tiles are filled from outside
//! (`tiles_set`, by a script, an agent or the web app); a few are made here from the household's
//! own sources (`rahmen.…`, read-only). A tile never draws itself: `board.rs` does that, the same
//! way for every sender.

use anyhow::Result;
use chrono::{Duration, NaiveDate, TimeZone};
use rusqlite::{params, OptionalExtension};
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
pub const MAX_LINES: usize = 16;
/// Cells a line of a list may carry, and how long a cell's value may be.
pub const MAX_CELLS: usize = 3;
pub const MAX_VALUE: usize = 8;
/// How long a summary may be: a tile's one line in the strip under a photo.
pub const MAX_SUMMARY: usize = 60;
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
    /// Something is running (a build, an agent at work): neither good nor bad yet.
    Busy,
}

/// A state as a sender writes it: one of the states, or `none` for no mark.
#[derive(Clone, Copy, PartialEq, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Ok,
    Warning,
    Problem,
    Busy,
    None,
}

impl Mark {
    pub fn state(self) -> Option<State> {
        match self {
            Mark::Ok => Some(State::Ok),
            Mark::Warning => Some(State::Warning),
            Mark::Problem => Some(State::Problem),
            Mark::Busy => Some(State::Busy),
            Mark::None => None,
        }
    }
}

/// One line of a list: plain text, or a record with cells, indent or as a heading (#51).
/// A record that has none of these is stored as plain text, so old lists stay as they were.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Line {
    Plain(String),
    Row(Row),
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Row {
    #[serde(default)]
    pub text: String,
    /// Up to three, set as columns on the right; the same position is the same column.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cells: Vec<Cell>,
    /// 0 to 2 steps in, e.g. a pull request stacked on another.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indent: u8,
    /// A sub-heading: bold, without cells.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub head: bool,
}

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Cell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl Line {
    pub fn text(&self) -> &str {
        match self {
            Line::Plain(t) => t,
            Line::Row(r) => &r.text,
        }
    }
    pub fn head(&self) -> bool {
        matches!(self, Line::Row(r) if r.head)
    }
}

impl From<String> for Line {
    fn from(s: String) -> Line {
        Line::Plain(s)
    }
}

impl From<&str> for Line {
    fn from(s: &str) -> Line {
        Line::Plain(s.to_string())
    }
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
        /// A mark by the value, e.g. a count of things waiting that is a problem (#51).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<State>,
    },
    List {
        lines: Vec<Line>,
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
    /// What the tile says in one line, in a strip under a photo; empty = rahmen decides.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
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

    fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Tile> {
        let body: String = r.get("body")?;
        let stored = serde_json::from_str(&body).unwrap_or(Stored { body: Body::Text { text: String::new() }, summary: String::new() });
        Ok(Tile {
            key: r.get("key")?,
            label: r.get("label")?,
            body: stored.body,
            summary: stored.summary,
            updated: r.get("updated")?,
            changed: r.get("changed")?,
            valid_minutes: r.get("valid_minutes")?,
            owner: r.get("owner")?,
            deleted_at: r.get("deleted_at")?,
            day: r.get("day")?,
        })
    }
}

/// The `body` column: the content and, when a sender gave one, its summary. Without a summary
/// it is exactly the body as it was stored before #51.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    body: Body,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    summary: String,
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
    // list: strings, or records {text, state, value, cells, indent, head}
    pub lines: Option<Vec<Value>>,
    // status, and optional on a number
    pub state: Option<Mark>,
    /// One line for a strip under a photo; sticks, "" clears it.
    pub summary: Option<String>,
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
            "summary": format!("optional, up to {MAX_SUMMARY} characters: what the tile says in one line in a strip under a photo; sticks, \"\" clears it"),
            "valid_minutes": "after this long without a delivery the tile shows its age; 0 = never",
        },
        "kinds": {
            "number": {
                "value": "the number (needed, unless history is given: then its last entry)",
                "unit": "short, e.g. 'h' or '%'; sticks",
                "good": "up | down | none: which direction is good news; colours the change; sticks",
                "history": "recent values, oldest first, ending with the current one; without it the server keeps one value per day itself",
                "state": "optional: ok | warning | problem | busy, a mark by the value; sticks, none clears it",
            },
            "list": {
                "lines": format!("up to {MAX_LINES} short lines, shown as far as they fit; each a text, or an object {{text, state, value}} or {{text, cells, indent, head}}"),
                "line.state": "ok | warning | problem | busy | none: a mark at the right",
                "line.value": format!("up to {MAX_VALUE} characters at the right, e.g. '3/5' or '12 min'"),
                "line.cells": format!("up to {MAX_CELLS} of {{state, value}}, set as columns; cells that do not fit go from the right. Either cells or state/value"),
                "line.indent": "0 to 2 steps in",
                "line.head": "true: a sub-heading, bold, without cells",
            },
            "status": { "state": "ok | warning | problem | busy", "text": "one line saying what is the matter" },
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

pub(crate) fn short(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

/// Builds the new content from the delivery and what the tile held before.
fn merge(old: Option<&Tile>, i: &Input, today: &str) -> Result<Body, String> {
    let kind = i.kind.as_deref().or(old.map(|t| t.body.kind())).ok_or_else(|| tr!("A new tile needs its kind: number, list, status or text.", "Eine neue Kachel braucht ihre Art: number, list, status oder text."))?;
    // only what belongs to the same kind carries over
    let old = old.map(|t| (&t.body, t.day.as_str())).filter(|(b, _)| b.kind() == kind);
    match kind {
        "number" => {
            let (o_unit, o_good, o_hist, o_day, o_state) = match old {
                Some((Body::Number { unit, good, history, state, .. }, day)) => (unit.clone(), *good, history.clone(), day, *state),
                _ => (String::new(), Good::None, vec![], "", None),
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
            // like unit and good the state sticks; "none" takes it away
            let state = i.state.map_or(o_state, Mark::state);
            Ok(Body::Number { value, unit: i.unit.as_deref().map(|u| short(u, 8)).unwrap_or(o_unit), good: i.good.unwrap_or(o_good), history, state })
        }
        "list" => {
            let lines = i.lines.as_ref().ok_or_else(|| tr!("A list needs lines.", "Eine Liste braucht Zeilen."))?;
            let mut out = Vec::new();
            for (n, l) in lines.iter().enumerate() {
                if let Some(line) = line(l, n + 1)? {
                    out.push(line);
                }
            }
            out.truncate(MAX_LINES);
            Ok(Body::List { lines: out })
        }
        "status" => {
            let o_text = match old {
                Some((Body::Status { text, .. }, _)) => text.clone(),
                _ => String::new(),
            };
            let state = i.state.and_then(Mark::state).ok_or_else(|| tr!("A status needs its state: ok, warning, problem or busy.", "Ein Status braucht seinen Zustand: ok, warning, problem oder busy."))?;
            Ok(Body::Status { state, text: i.text.as_deref().map(|t| short(t, MAX_TEXT)).unwrap_or(o_text) })
        }
        "text" => Ok(Body::Text { text: short(i.text.as_deref().ok_or_else(|| tr!("A text tile needs its text.", "Eine Textkachel braucht ihren Text."))?, MAX_TEXT) }),
        other => Err(tr!("Unknown kind “{other}”: number, list, status or text.", "Unbekannte Art „{other}“: number, list, status oder text.")),
    }
}

/// What a sender writes for one line of a list.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RowIn {
    #[serde(default)]
    text: String,
    state: Option<Mark>,
    value: Option<String>,
    cells: Option<Vec<CellIn>>,
    #[serde(default)]
    indent: u8,
    #[serde(default)]
    head: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CellIn {
    state: Option<Mark>,
    value: Option<String>,
}

/// One delivered line of a list; `None` when it says nothing (an empty line is left out).
fn line(v: &Value, n: usize) -> Result<Option<Line>, String> {
    let r: RowIn = match v {
        Value::String(s) => {
            let text = short(s, MAX_TEXT);
            return Ok((!text.is_empty()).then_some(Line::Plain(text)));
        }
        Value::Object(_) => serde_json::from_value(v.clone()).map_err(|e| tr!("Line {n}: {e}", "Zeile {n}: {e}"))?,
        _ => return Err(tr!("Line {n}: a text or an object with text, state, value, cells, indent, head.", "Zeile {n}: ein Text oder ein Objekt mit text, state, value, cells, indent, head.")),
    };
    let cell = |state: Option<Mark>, value: Option<&str>| Cell { state: state.and_then(Mark::state), value: value.map(|v| short(v, MAX_VALUE)).unwrap_or_default() };
    let cells: Vec<Cell> = match (&r.cells, r.state.is_some() || r.value.is_some()) {
        (Some(_), true) => return Err(tr!("Line {n}: either state and value, or cells, not both.", "Zeile {n}: entweder state und value oder cells, nicht beides.")),
        (Some(c), false) if c.len() > MAX_CELLS => return Err(tr!("Line {n}: at most {MAX_CELLS} cells.", "Zeile {n}: höchstens {MAX_CELLS} Zellen.")),
        (Some(c), false) => c.iter().map(|c| cell(c.state, c.value.as_deref())).collect(),
        (None, true) => vec![cell(r.state, r.value.as_deref())],
        (None, false) => vec![],
    };
    // a cell without state and value only keeps its column; at the end of a line it is nothing
    let mut cells = cells;
    while cells.last().is_some_and(|c| c.state.is_none() && c.value.is_empty()) {
        cells.pop();
    }
    if r.head && !cells.is_empty() {
        return Err(tr!("Line {n}: a heading has no cells.", "Zeile {n}: Eine Überschrift hat keine Zellen."));
    }
    let text = short(&r.text, MAX_TEXT);
    if text.is_empty() && cells.is_empty() {
        return Ok(None);
    }
    let row = Row { text, cells, indent: r.indent.min(2), head: r.head };
    Ok(Some(if row.cells.is_empty() && row.indent == 0 && !row.head { Line::Plain(row.text) } else { Line::Row(row) }))
}

/// A tile as a delivery would make it, without storing it: for previews.
pub fn draft(old: Option<&Tile>, key: &str, input: &Input, tz: chrono_tz::Tz) -> Result<Tile, String> {
    let t = now();
    let today = tz.timestamp_opt(t, 0).single().map(|d| d.date_naive().to_string()).unwrap_or_default();
    let body = merge(old, input, &today)?;
    let label = input.label.as_deref().map(|l| short(l, 60)).filter(|l| !l.is_empty()).or(old.map(|o| o.label.clone())).unwrap_or_else(|| key.to_string());
    let mut tile = own(key, label, body, t);
    tile.summary = summary(old, input);
    Ok(tile)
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
    let summary = summary(old.as_ref(), input);
    let same = old.as_ref().is_some_and(|o| o.body == body && o.label == label && o.summary == summary);
    let changed = old.as_ref().filter(|_| same).map_or(t, |o| o.changed);
    let owner = old.as_ref().map(|o| o.owner.clone()).unwrap_or(owner.map(str::to_string));
    let text = serde_json::to_string(&Stored { body, summary }).map_err(|e| e.to_string())?;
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

/// A summary sticks like the label; an empty one takes it away.
fn summary(old: Option<&Tile>, input: &Input) -> String {
    match &input.summary {
        Some(s) => short(s, MAX_SUMMARY),
        None => old.map(|o| o.summary.clone()).unwrap_or_default(),
    }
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

pub(crate) fn own(key: &str, label: String, body: Body, changed: i64) -> Tile {
    Tile { key: key.into(), label, body, summary: String::new(), updated: changed, changed, valid_minutes: None, owner: None, deleted_at: None, day: String::new() }
}

/// Tiles made from the household's sources, as far as these are set up: the weather and the
/// appointments of today and tomorrow. Their time is the start of the day they speak of, so they
/// never look newer than they are.
pub fn built_in(sc: &Sched, date: NaiveDate) -> Vec<Tile> {
    let mut out = of_the_day(sc, date);
    out.extend(crate::sources::registry::tiles(sc.db, &sc.s));
    out.extend(dish(sc, date));
    out
}

/// What is cooked on the day, with its ingredients; there once the household has a recipe, so
/// it can be put on a page on any day.
fn dish(sc: &Sched, date: NaiveDate) -> Option<Tile> {
    let r = crate::recipes::of_day(sc.db, date);
    if r.is_none() && crate::recipes::list(sc.db).is_empty() {
        return None;
    }
    let midnight = sc.tz.from_local_datetime(&date.and_hms_opt(0, 0, 0)?).earliest().map_or(0, |t| t.timestamp());
    let r = r.unwrap_or_else(|| crate::recipes::Recipe { title: trh!("Nothing planned", "Nichts geplant"), ..Default::default() });
    let lines = std::iter::once(r.title.clone()).chain(r.ingredients.lines().map(str::to_string)).map(Line::Plain).collect();
    let mut t = own(crate::info::RECIPE, trh!("Cooking today", "Heute gibt’s"), Body::List { lines }, midnight);
    t.summary = r.title;
    Some(t)
}


fn of_the_day(sc: &Sched, date: NaiveDate) -> Vec<Tile> {
    let Some(d) = crate::sources::day_data(sc.db, &sc.s, date, false, false) else { return vec![] };
    let midnight = sc.tz.from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap_or_default()).earliest().map(|t| t.timestamp()).unwrap_or(0);
    let mut out = Vec::new();
    if sc.s.info.weather.configured() {
        let w = &d.weather;
        let text = if w.line.is_empty() { format!("{}°", w.temp) } else { format!("{}° · {}", w.temp, w.line) };
        out.push(own("rahmen.weather", trh!("Weather", "Wetter"), Body::Text { text }, midnight));
    }
    let events = |day: &crate::info::DayData| -> Vec<Line> {
        day.events.iter().map(|e| Line::Plain(if e.time.is_empty() { e.text.clone() } else { format!("{} {}", e.time, e.text) })).take(MAX_LINES).collect()
    };
    out.push(own("rahmen.today", trh!("Today", "Heute"), Body::List { lines: events(&d) }, midnight));
    if let Some(next) = d.tomorrow.as_deref() {
        out.push(own("rahmen.tomorrow", trh!("Tomorrow", "Morgen"), Body::List { lines: events(next) }, midnight + Duration::days(1).num_seconds()));
    }
    // the time of day as the frame's pictures go: from noon today's bins are out, from the
    // evening on everything is about the next day
    let (afternoon, evening) = if date == sc.date_of(now()) {
        let hm = chrono::Utc.timestamp_opt(now(), 0).single().map(|t| t.with_timezone(&sc.tz).format("%H:%M").to_string()).unwrap_or_default();
        (hm.as_str() >= NOON, hm.as_str() >= crate::sched::EVENING)
    } else {
        (false, false)
    };
    let from = if evening { date + Duration::days(1) } else { date };
    let l = crate::i18n::household();
    let kids = crate::sources::kid_days(sc.db, &sc.s, date, from, l);
    let waste = crate::sources::waste_next(sc.db, &sc.s, if afternoon { date + Duration::days(1) } else { date });
    out.extend(of_the_sources(&d.weather.trips, &kids, &waste, date, midnight, l));
    out
}

/// From this time on the bins of the day are out (the frame: its pictures after the first).
const NOON: &str = "12:00";

/// The old sources' tiles (#68): the bins, the holidays, homework and a timetable per child,
/// for the small panels' pages. Each only when its source has something to say.
pub(crate) fn of_the_sources(trips: &[crate::info::TripView], kids: &[crate::sources::KidDay], waste: &[(String, NaiveDate)], today: NaiveDate, midnight: i64, l: crate::i18n::Lang) -> Vec<Tile> {
    use crate::info::Status;
    let mut out = Vec::new();
    let row = |text: &str, cells: Vec<Cell>, head: bool| Line::Row(Row { text: short(text, MAX_TEXT), cells, indent: 0, head });
    let plain = |text: &str| Line::Plain(short(text, MAX_TEXT));
    let cell = |state: Option<State>, value: String| Cell { state, value: short(&value, MAX_VALUE) };
    // the bins: each with the day of its next pickup
    if !waste.is_empty() {
        let when = |day: NaiveDate| match (day - today).num_days() {
            0 => tr_in!(l, "today", "heute"),
            1 => tr_in!(l, "tomorrow", "morgen"),
            _ => {
                let long = crate::info::short_date_in(day, l);
                if long.chars().count() <= MAX_VALUE { long } else { day.format("%-d.%-m.").to_string() }
            }
        };
        let lines = waste.iter().take(MAX_LINES).map(|(bin, day)| row(bin, vec![cell(None, when(*day))], false)).collect();
        let mut t = own("rahmen.waste", tr_in!(l, "Bins", "Abfuhr"), Body::List { lines }, midnight);
        if let Some((bin, day)) = waste.first() {
            let w = when(*day);
            t.summary = short(&format!("{bin} {w}"), MAX_SUMMARY);
        }
        out.push(t);
    }
    // the holidays: the next one in full, those behind it with their countdown
    if let Some(first) = trips.first() {
        let mut lines = vec![];
        for (i, tr) in trips.iter().enumerate() {
            lines.push(row(&tr.title, vec![], true));
            lines.push(plain(&tr.when));
            if i == 0 {
                if let Some((_, w)) = &tr.weather {
                    lines.push(plain(w));
                }
                lines.extend(tr.ski.iter().map(|(name, snow)| plain(&format!("{name}: {snow}"))));
                lines.extend(tr.todo.iter().map(|x| row(x, vec![cell(Some(State::Warning), String::new())], false)));
            }
        }
        lines.truncate(MAX_LINES);
        let mut t = own("rahmen.trip", tr_in!(l, "Holidays", "Urlaub"), Body::List { lines }, midnight);
        t.summary = short(&format!("{} · {}", first.title, first.when), MAX_SUMMARY);
        out.push(t);
    }
    if kids.is_empty() {
        return out;
    }
    // homework due on each child's next school day
    let mut lines = vec![];
    for k in kids.iter().filter(|k| !k.kid.homework.is_empty()) {
        lines.push(row(&k.kid.name, vec![], true));
        lines.extend(k.kid.homework.iter().map(|x| plain(x)));
    }
    let n: usize = kids.iter().map(|k| k.kid.homework.len()).sum();
    lines.truncate(MAX_LINES);
    let mut t = own("rahmen.homework", tr_in!(l, "Homework", "Hausaufgaben"), Body::List { lines }, midnight);
    t.summary = if n == 0 { tr_in!(l, "no homework", "keine Hausaufgaben") } else { tr_in!(l, "{n} for next time", "{n} fürs nächste Mal") };
    out.push(t);
    // a timetable per child: its next day with lessons, the note first (a small tile cuts
    // the lessons, not the note), marked with the day's worst
    let mut keys = std::collections::HashSet::new();
    for (i, k) in kids.iter().enumerate() {
        let mark = |s: Status| match s {
            Status::Normal => None,
            Status::Cancelled => Some((State::Problem, tr_in!(l, "off", "entfällt"))),
            Status::Substitution => Some((State::Warning, tr_in!(l, "sub", "Vertr."))),
            Status::Changed => Some((State::Warning, tr_in!(l, "changed", "geänd."))),
        };
        let mut lines: Vec<Line> = k
            .kid
            .note
            .iter()
            .map(|(s, n)| row(n, vec![cell(Some(mark(*s).map_or(State::Warning, |m| m.0)), String::new())], false))
            .collect();
        lines.extend(k.kid.lessons.iter().map(|x| {
            let cells = mark(x.status).map(|(st, v)| vec![cell(Some(st), v)]).unwrap_or_default();
            row(&format!("{}. {}", x.no, x.subject), cells, false)
        }));
        if k.data && k.kid.lessons.is_empty() {
            lines.push(plain(&tr_in!(l, "No lessons in the next days", "Kein Unterricht in den nächsten Tagen")));
        }
        lines.truncate(MAX_LINES);
        let name = &k.kid.name;
        let label = if k.date == today || k.kid.lessons.is_empty() { name.clone() } else { format!("{name} · {}", crate::info::short_date_in(k.date, l)) };
        let base = format!("rahmen.timetable.{}", kid_slug(name, i));
        let key = (1..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|x| keys.insert(x.clone())).unwrap_or(base);
        let mut t = own(&key, short(&label, 60), Body::List { lines }, midnight);
        t.summary = k.kid.note.as_ref().map(|(_, n)| short(n, MAX_SUMMARY)).unwrap_or_default();
        out.push(t);
    }
    out
}

/// A child's part of a tile key: the name in small letters, umlauts written out, the rest
/// dropped ("Lea-Marie" → "leamarie"); `kid<N>` when nothing is left.
pub(crate) fn kid_slug(name: &str, i: usize) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        match c {
            'a'..='z' | '0'..='9' => s.push(c),
            'ä' => s.push_str("ae"),
            'ö' => s.push_str("oe"),
            'ü' => s.push_str("ue"),
            'ß' => s.push_str("ss"),
            'à' | 'á' | 'â' => s.push('a'),
            'è' | 'é' | 'ê' => s.push('e'),
            'ì' | 'í' | 'î' => s.push('i'),
            'ò' | 'ó' | 'ô' => s.push('o'),
            'ù' | 'ú' | 'û' => s.push('u'),
            'ç' => s.push('c'),
            'ñ' => s.push('n'),
            _ => {}
        }
    }
    s.truncate(40);
    if s.is_empty() { format!("kid{}", i + 1) } else { s }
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
        assert_eq!(t.body, Body::Number { value: 15.0, unit: "h".into(), good: Good::Down, history: vec![15.0], state: None });
        // yesterday's value stays when a new day begins
        db.conn().execute("UPDATE tiles SET day='2000-01-01'", []).unwrap();
        let t = set(&db, "work.open", &input(json!({"value": 9})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { ref history, .. } if history == &[15.0, 9.0]));
        // a sender's own history replaces it
        let t = set(&db, "work.open", &input(json!({"history": [1, 2, 3]})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { value, ref history, .. } if value == 3.0 && history.len() == 3));
    }

    /// The old sources' tiles: the bins with their day, the holidays with their reminders,
    /// homework, a timetable per child with its changes marked, and keys that are valid and
    /// each once.
    #[test]
    fn the_old_sources_make_tiles() {
        use crate::i18n::Lang;
        use crate::sources::KidDay;
        let date = NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
        let d = crate::info::placeholder(date, false, true);
        let h = crate::info::placeholder(date, true, true);
        let mut kids: Vec<KidDay> = d.kids.iter().zip(&h.kids).map(|(k, hk)| KidDay { kid: crate::info::Kid { homework: hk.homework.clone(), ..k.clone() }, date, data: true }).collect();
        // a second Mia, a child without lessons this week, one Untis has sent nothing for
        kids.push(KidDay { kid: d.kids[0].clone(), date, data: true });
        kids.push(KidDay { kid: crate::info::Kid { name: "Tom".into(), lessons: vec![], note: None, homework: vec![] }, date, data: true });
        kids.push(KidDay { kid: crate::info::Kid { name: "Ida".into(), lessons: vec![], note: Some((crate::info::Status::Normal, "no data from Untis".into())), homework: vec![] }, date, data: false });
        let waste = vec![("Restmüll".to_string(), date + Duration::days(1)), ("Papier".to_string(), date + Duration::days(9))];
        let tiles = of_the_sources(&d.weather.trips, &kids, &waste, date, 0, Lang::De);
        let by = |k: &str| tiles.iter().find(|t| t.key == k).unwrap_or_else(|| panic!("{k} missing"));
        let list = |k: &str| match &by(k).body {
            Body::List { lines } => lines.clone(),
            _ => panic!("{k} is no list"),
        };
        assert!(tiles.iter().all(|t| valid_key(&t.key)));
        let keys: std::collections::HashSet<&str> = tiles.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys.len(), tiles.len(), "every key once");
        // the bins
        assert_eq!(by("rahmen.waste").summary, "Restmüll morgen");
        assert!(matches!(&list("rahmen.waste")[1], Line::Row(r) if r.cells[0].value == "Do 21.1."));
        // the holiday's reminders are marked
        assert!(by("rahmen.trip").summary.contains(&d.weather.trips[0].title));
        let todo = &d.weather.trips[0].todo;
        assert!(!todo.is_empty());
        assert!(list("rahmen.trip").iter().any(|x| matches!(x, Line::Row(r) if r.text == todo[0] && r.cells[0].state == Some(State::Warning))));
        // homework, counted
        let n: usize = kids.iter().map(|k| k.kid.homework.len()).sum();
        assert!(n > 0);
        assert_eq!(by("rahmen.homework").summary, format!("{n} fürs nächste Mal"));
        // timetables: the note first with the day's worst, lessons by the school's numbers
        let mia = list("rahmen.timetable.mia");
        assert!(matches!(&mia[0], Line::Row(r) if r.cells[0].state == Some(State::Problem) && r.cells[0].value.is_empty()));
        assert!(mia.iter().any(|x| matches!(x, Line::Row(r) if r.text.starts_with("3. ") && r.cells[0].value == "entfällt")));
        assert!(keys.contains("rahmen.timetable.mia-2"));
        assert!(matches!(&list("rahmen.timetable.tom")[..], [Line::Plain(t)] if t == "Kein Unterricht in den nächsten Tagen"));
        let ida = list("rahmen.timetable.ida");
        assert!(ida.len() == 1 && matches!(&ida[0], Line::Row(r) if r.text == "no data from Untis" && r.cells[0].state == Some(State::Warning)));
        assert_eq!(by("rahmen.timetable.ida").label, "Ida");
        // nothing set up, no tiles
        assert!(of_the_sources(&[], &[], &[], date, 0, Lang::En).is_empty());
        assert_eq!((kid_slug("Lea-Marie", 0), kid_slug("Jörg", 1), kid_slug("李", 2)), ("leamarie".into(), "joerg".into(), "kid3".into()));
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

    /// Tiles stored before #51 read and write back byte for byte, and say nothing new.
    #[test]
    fn old_tiles_stay_as_they_were() {
        for old in [
            r#"{"kind":"number","value":12.0,"unit":"h","good":"down","history":[3.0,12.0]}"#,
            r#"{"kind":"list","lines":["one","two"]}"#,
            r#"{"kind":"status","state":"warning","text":"slow"}"#,
            r#"{"kind":"text","text":"hello"}"#,
        ] {
            let s: Stored = serde_json::from_str(old).unwrap();
            assert!(s.summary.is_empty());
            assert_eq!(serde_json::to_string(&s).unwrap(), old);
            assert_eq!(serde_json::to_string(&s.body).unwrap(), old);
        }
        // what the old forms store now is what they stored before
        let db = db();
        set(&db, "a", &input(json!({"kind": "list", "lines": ["one", {"text": "two"}]})), None, TZ).unwrap();
        let body: String = db.conn().query_row("SELECT body FROM tiles WHERE key='a'", [], |r| r.get(0)).unwrap();
        assert_eq!(body, r#"{"kind":"list","lines":["one","two"]}"#);
        set(&db, "n", &input(json!({"kind": "number", "value": 4})), None, TZ).unwrap();
        let body: String = db.conn().query_row("SELECT body FROM tiles WHERE key='n'", [], |r| r.get(0)).unwrap();
        assert_eq!(body, r#"{"kind":"number","value":4.0,"unit":"","good":"none","history":[4.0]}"#);
        let shown = serde_json::to_value(get(&db, "n").unwrap()).unwrap();
        assert!(shown.get("summary").is_none() && shown.get("state").is_none());
        // the description senders read keeps every key it had
        let k = kinds();
        for (kind, field) in [("number", "value"), ("number", "unit"), ("number", "good"), ("number", "history"), ("list", "lines"), ("status", "state"), ("status", "text"), ("text", "text")] {
            assert!(k["kinds"][kind][field].is_string(), "{kind}.{field}");
        }
        assert!(k["common"]["kind"].is_string() && k["common"]["label"].is_string() && k["common"]["valid_minutes"].is_string());
    }

    /// Lines as records (#51): shorthand and cells, what is tidied, and what is refused.
    #[test]
    fn lines_with_cells() {
        let db = db();
        let lines = |v: Value| set(&db, "l", &input(json!({"kind": "list", "lines": v})), None, TZ).map(|t| match t.body {
            Body::List { lines } => lines,
            _ => unreachable!(),
        });
        let got = lines(json!([
            {"text": "rahmen", "head": true},
            {"text": "tiles", "state": "busy", "value": "3 of 5 checks"},
            {"text": "kindle", "cells": [{"state": "problem"}, {"value": "7"}, {}], "indent": 5},
            {"text": "", "cells": []},
            "plain"
        ]))
        .unwrap();
        assert_eq!(got.len(), 4, "an empty record is left out");
        assert_eq!(got[0], Line::Row(Row { text: "rahmen".into(), cells: vec![], indent: 0, head: true }));
        assert_eq!(got[1], Line::Row(Row { text: "tiles".into(), cells: vec![Cell { state: Some(State::Busy), value: "3 of 5 c".into() }], indent: 0, head: false }));
        // the empty last cell goes, the indent is at most 2
        assert_eq!(got[2], Line::Row(Row { text: "kindle".into(), cells: vec![Cell { state: Some(State::Problem), value: String::new() }, Cell { state: None, value: "7".into() }], indent: 2, head: false }));
        assert_eq!(got[3], Line::Plain("plain".into()));
        // "none" is no mark
        assert_eq!(lines(json!([{"text": "x", "state": "none", "value": "1"}])).unwrap()[0], Line::Row(Row { text: "x".into(), cells: vec![Cell { state: None, value: "1".into() }], indent: 0, head: false }));
        for bad in [
            json!([{"text": "x", "state": "ok", "cells": [{"state": "ok"}]}]),
            json!([{"text": "x", "cells": [{}, {}, {}, {}]}]),
            json!([{"text": "x", "head": true, "value": "1"}]),
            json!([{"text": "x", "colour": "red"}]),
            json!([{"text": "x", "cells": [{"state": "purple"}]}]),
            json!([12]),
        ] {
            assert!(lines(bad.clone()).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
        assert_eq!(lines(json!(many)).unwrap().len(), MAX_LINES);
    }

    /// A number may carry a state, which sticks; a status may be busy; a summary sticks too.
    #[test]
    fn states_and_summaries() {
        let db = db();
        let t = set(&db, "n", &input(json!({"kind": "number", "value": 3, "state": "problem", "summary": "3 waiting"})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { state: Some(State::Problem), .. }) && t.summary == "3 waiting");
        let t = set(&db, "n", &input(json!({"value": 2})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { state: Some(State::Problem), .. }) && t.summary == "3 waiting");
        db.conn().execute("UPDATE tiles SET changed=5", []).unwrap();
        let t = set(&db, "n", &input(json!({"value": 2, "state": "none", "summary": ""})), None, TZ).unwrap();
        assert!(matches!(t.body, Body::Number { state: None, .. }) && t.summary.is_empty() && t.changed > 5);
        db.conn().execute("UPDATE tiles SET changed=5", []).unwrap();
        let t = set(&db, "n", &input(json!({"summary": "quiet", "value": 2})), None, TZ).unwrap();
        assert!(t.changed > 5, "a new summary is a change");
        let t = set(&db, "s", &input(json!({"kind": "status", "state": "busy"})), None, TZ).unwrap();
        assert_eq!(t.body, Body::Status { state: State::Busy, text: String::new() });
        assert!(set(&db, "s", &input(json!({"state": "none"})), None, TZ).is_err(), "a status needs a state");
    }

    /// `rahmen.github`: columns under their heads, the owner only when there are several,
    /// and nothing at all when the repositories are quiet.
    #[test]
    fn github_activity_as_a_list() {
        use crate::sources::github::{tile as github, Activity};
        let a = |repo: &str, issues, pulls, comments| Activity { repo: repo.into(), issues, pulls, comments };
        let t = github(&[a("octocat/hello", 2, 7, 1), a("octocat/quiet-ish", 1, 0, 0)], 1_000);
        assert_eq!((t.key.as_str(), t.updated, t.summary.as_str()), ("rahmen.github", 1_000, "hello 10, quiet-ish 1"));
        assert!(t.built_in() && !t.stale(1_000 + 60 * 60) && t.stale(1_000 + 4 * 60 * 60));
        let Body::List { lines } = &t.body else { panic!() };
        let cells = |l: &Line| match l {
            Line::Row(r) => (r.text.clone(), r.cells.iter().map(|c| c.value.clone()).collect::<Vec<_>>()),
            Line::Plain(t) => (t.clone(), vec![]),
        };
        assert_eq!(lines.len(), 3);
        assert_eq!(cells(&lines[0]).1.len(), 3, "a line of heads");
        assert_eq!(cells(&lines[1]), ("hello".into(), vec!["2".to_string(), "7".into(), "1".into()]));
        assert_eq!(cells(&lines[2]), ("quiet-ish".into(), vec!["1".to_string()]));
        let t = github(&[a("octocat/hello", 0, 1, 0), a("someone/else", 0, 0, 1)], 0);
        let Body::List { lines } = &t.body else { panic!() };
        assert_eq!(cells(&lines[1]), ("octocat/hello".into(), vec![String::new(), "1".into()]));
        let many: Vec<Activity> = (0..40).map(|i| a(&format!("o/r{i}"), 1, 0, 0)).collect();
        assert!(matches!(github(&many, 0).body, Body::List { ref lines } if lines.len() == MAX_LINES));
        assert!(matches!(github(&[], 0).body, Body::List { ref lines } if lines.is_empty()));
    }

    /// The real thing: `GITHUB_TOKEN=… cargo test --release github_live -- --ignored --nocapture`
    /// (GITHUB_REPOS="owner/name …" to name them) fetches and writes the tile's preview.
    #[test]
    #[ignore]
    fn github_live() {
        use crate::sources::{github, registry::Client};
        let repos: Vec<String> = std::env::var("GITHUB_REPOS").unwrap_or_default().split_whitespace().map(str::to_string).collect();
        let activity = github::fetch(&Client::new(&github::DEF, &serde_json::Map::new()), &std::env::var("GITHUB_TOKEN").unwrap(), &repos, now()).unwrap();
        println!("{activity:?}");
        let db = db();
        let png = crate::pages::tile_preview(&Sched::new(&db), &crate::panels::Hung::flat(&crate::panels::E1002), &github::tile(&activity, now())).unwrap();
        let path = std::env::temp_dir().join("rahmen-github.png");
        std::fs::write(&path, png).unwrap();
        println!("{}", path.display());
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
        summary: v["summary"].as_str().unwrap_or("").into(),
        updated: v["updated"].as_i64().unwrap_or(0),
        changed: v["changed"].as_i64().unwrap_or(0),
        valid_minutes: v["valid_minutes"].as_i64(),
        owner: None,
        deleted_at: None,
        day: String::new(),
    }
}
