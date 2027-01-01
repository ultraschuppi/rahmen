//! Recipes: kept in the web app, and one of them on a display while somebody cooks.
//!
//! Showing one puts it before everything else the display would get, for a few hours. The
//! displays sleep and cannot be called, so it appears when a display next asks: at once when
//! somebody presses its button. It then sleeps until the recipe's time is over and goes back
//! to its normal picture by itself.
//!
//! A recipe is drawn as large as it fits. A small panel on battery that would need too small a
//! type gets pages instead: with a recipe on it sleeps until the end, so asking for the page it
//! already has before then is somebody pressing the button: it turns the page, and after the
//! last one the normal picture is back. Displays that ask by the clock (mains power, picture
//! addresses) or hold plenty (the large frame) get smaller type, and keep the recipe until
//! its time is over or it is taken off in the web app.

use anyhow::Result;
use image::{GrayImage, Rgb, RgbImage};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::board;
use crate::db::{now, Db};
use crate::info::Pen;
use crate::inks::Look;
use crate::pages::Frame;
use crate::panels::Hung;
use crate::sched::Sched;

/// Bump when drawing changes, so prepared pictures are made again.
pub const VERSION: u32 = 4;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS recipes (
    id          INTEGER PRIMARY KEY,
    title       TEXT NOT NULL,
    note        TEXT NOT NULL DEFAULT '',
    ingredients TEXT NOT NULL DEFAULT '',
    steps       TEXT NOT NULL DEFAULT '',
    source      TEXT NOT NULL DEFAULT '',
    updated     INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS recipe_plan (
    date   TEXT PRIMARY KEY,
    recipe INTEGER NOT NULL
);
"#;

const KV_SHOWING: &str = "recipe.showing";
pub const HOURS: std::ops::RangeInclusive<i64> = 1..=24;
pub const DEFAULT_HOURS: i64 = 3;
/// A display that wakes this close to the end (its clock is coarse) gets the normal picture.
const NEARLY_OVER: i64 = 60;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Recipe {
    pub id: i64,
    pub title: String,
    /// One line under the title: servings, time, oven.
    pub note: String,
    /// One per line; a line ending in ":" is a heading.
    pub ingredients: String,
    /// One per line, numbered when drawn; a line ending in ":" is a heading.
    pub steps: String,
    /// The page it was fetched from (`recipe_import.rs`); empty when typed.
    pub source: String,
    pub updated: i64,
}

/// What changes of a recipe; left out stays.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Input {
    pub title: Option<String>,
    pub note: Option<String>,
    pub ingredients: Option<String>,
    pub steps: Option<String>,
    /// Set by the import only.
    #[serde(skip)]
    pub source: Option<String>,
}

/// The recipe that is on: where, since when and until when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Showing {
    pub recipe: i64,
    /// One device; all of them when none is named.
    pub panel: Option<String>,
    pub since: i64,
    pub until: i64,
}

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Recipe> {
    Ok(Recipe { id: r.get("id")?, title: r.get("title")?, note: r.get("note")?, ingredients: r.get("ingredients")?, steps: r.get("steps")?, source: r.get("source")?, updated: r.get("updated")? })
}

pub fn list(db: &Db) -> Vec<Recipe> {
    let c = db.conn();
    let Ok(mut st) = c.prepare("SELECT * FROM recipes ORDER BY title COLLATE NOCASE, id") else { return vec![] };
    st.query_map([], from_row).map(|it| it.flatten().collect()).unwrap_or_default()
}

pub fn get(db: &Db, id: i64) -> Option<Recipe> {
    db.conn().query_row("SELECT * FROM recipes WHERE id=?", [id], from_row).optional().ok().flatten()
}

/// One line without control characters.
fn line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn lines(s: &str) -> String {
    s.lines().map(line).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Creates a recipe (`id` none) or changes one.
pub fn save(db: &Db, id: Option<i64>, input: Input) -> Result<Recipe, String> {
    let mut r = match id {
        Some(id) => get(db, id).ok_or_else(|| tr!("There is no such recipe.", "Dieses Rezept gibt es nicht."))?,
        None => Recipe::default(),
    };
    if let Some(v) = input.title {
        r.title = line(&v);
    }
    if let Some(v) = input.note {
        r.note = line(&v);
    }
    if let Some(v) = input.ingredients {
        r.ingredients = lines(&v);
    }
    if let Some(v) = input.steps {
        r.steps = lines(&v);
    }
    if let Some(v) = input.source {
        r.source = v;
    }
    if r.title.is_empty() {
        return Err(tr!("The recipe needs a name.", "Das Rezept braucht einen Namen."));
    }
    if r.ingredients.is_empty() && r.steps.is_empty() {
        return Err(tr!("The recipe needs ingredients or steps.", "Das Rezept braucht Zutaten oder Schritte."));
    }
    for (text, max) in [(&r.title, 80), (&r.note, 120), (&r.ingredients, 4000), (&r.steps, 12_000)] {
        if text.chars().count() > max {
            let start: String = text.chars().take(20).collect();
            return Err(tr!("“{start} …” is too long: at most {max} characters.", "„{start} …“ ist zu lang: höchstens {max} Zeichen."));
        }
    }
    r.updated = now();
    let c = db.conn();
    match id {
        Some(id) => c.execute("UPDATE recipes SET title=?, note=?, ingredients=?, steps=?, updated=? WHERE id=?", params![r.title, r.note, r.ingredients, r.steps, r.updated, id]),
        None => c.execute("INSERT INTO recipes(title, note, ingredients, steps, source, updated) VALUES(?,?,?,?,?,?)", params![r.title, r.note, r.ingredients, r.steps, r.source, r.updated]),
    }
    .map_err(|e| e.to_string())?;
    if id.is_none() {
        r.id = c.last_insert_rowid();
    }
    Ok(r)
}

pub fn delete(db: &Db, id: i64) -> bool {
    let c = db.conn();
    let _ = c.execute("DELETE FROM recipe_plan WHERE recipe=?", [id]);
    c.execute("DELETE FROM recipes WHERE id=?", [id]).is_ok_and(|n| n > 0)
}

/// What a list of recipes did (`add`).
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Added {
    pub added: usize,
    /// There already: the same source, or the same text.
    pub skipped: usize,
    /// Which could not be used, and why.
    pub errors: Vec<String>,
}

/// Adds many at once: from our own export, or schema.org recipes as other recipe keepers
/// export them. What is there already stays as it is.
pub fn add(db: &Db, items: &[serde_json::Value]) -> Added {
    let mut out = Added::default();
    let mut have = list(db);
    for (i, v) in items.iter().enumerate() {
        let input = crate::recipe_import::from_json(v);
        let name = input.as_ref().ok().and_then(|n| n.title.clone()).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| format!("{}", i + 1));
        let there = |n: &Input| {
            let same = |a: &Option<String>, b: &str, f: fn(&str) -> String| f(a.as_deref().unwrap_or_default()) == b;
            have.iter().any(|r| (!r.source.is_empty() && n.source.as_deref() == Some(r.source.as_str())) || (same(&n.title, &r.title, line) && same(&n.ingredients, &r.ingredients, lines) && same(&n.steps, &r.steps, lines)))
        };
        match input {
            Ok(n) if there(&n) => out.skipped += 1,
            Ok(n) => match save(db, None, n) {
                Ok(r) => {
                    have.push(r);
                    out.added += 1;
                }
                Err(e) => out.errors.push(format!("{name}: {e}")),
            },
            Err(e) => out.errors.push(format!("{name}: {e}")),
        }
    }
    out
}

// -- planning --------------------------------------------------------------------------

/// What is cooked on which day.
#[derive(Debug, PartialEq, Serialize)]
pub struct Planned {
    pub date: String,
    pub recipe: i64,
    pub title: String,
}

/// Plans a recipe for a day, in place of the one before; none frees the day.
pub fn plan_day(db: &Db, date: chrono::NaiveDate, recipe: Option<i64>) -> Result<()> {
    let c = db.conn();
    match recipe {
        Some(id) => c.execute("INSERT INTO recipe_plan(date, recipe) VALUES(?,?) ON CONFLICT(date) DO UPDATE SET recipe=excluded.recipe", params![date.to_string(), id])?,
        None => c.execute("DELETE FROM recipe_plan WHERE date=?", [date.to_string()])?,
    };
    Ok(())
}

/// The plan from a day on, soonest first.
pub fn planned(db: &Db, from: chrono::NaiveDate) -> Vec<Planned> {
    let c = db.conn();
    let Ok(mut st) = c.prepare("SELECT p.date, p.recipe, r.title FROM recipe_plan p JOIN recipes r ON r.id=p.recipe WHERE p.date>=? ORDER BY p.date") else { return vec![] };
    st.query_map([from.to_string()], |r| Ok(Planned { date: r.get(0)?, recipe: r.get(1)?, title: r.get(2)? })).map(|it| it.flatten().collect()).unwrap_or_default()
}

/// What is cooked on a day.
pub fn of_day(db: &Db, date: chrono::NaiveDate) -> Option<Recipe> {
    db.conn().query_row("SELECT r.* FROM recipe_plan p JOIN recipes r ON r.id=p.recipe WHERE p.date=?", [date.to_string()], from_row).optional().ok().flatten()
}

// -- showing ---------------------------------------------------------------------------

/// Puts a recipe on `panel` (or every display) for `hours`; it takes the place of the one before.
pub fn show(db: &Db, recipe: &Recipe, panel: Option<String>, hours: i64) -> Result<Showing> {
    let t = now();
    let s = Showing { recipe: recipe.id, panel, since: t, until: t + hours * 3600 };
    db.set_kv(KV_SHOWING, &serde_json::to_string(&s)?)?;
    // the pages turned the last time
    db.conn().execute("DELETE FROM settings WHERE key LIKE 'recipe.page.%'", [])?;
    changed(db);
    Ok(s)
}

/// Takes it off again; the displays notice when they next ask.
pub fn hide(db: &Db) -> Result<()> {
    db.conn().execute("DELETE FROM settings WHERE key=? OR key LIKE 'recipe.page.%'", [KV_SHOWING])?;
    changed(db);
    Ok(())
}

/// Picture addresses answer from memory for a while: not across this.
fn changed(db: &Db) {
    for d in db.devices() {
        crate::picture::forget(&d.device_id);
    }
}

/// The recipe that is on somewhere at `t`.
pub fn showing(db: &Db, t: i64) -> Option<(Showing, Recipe)> {
    let s: Showing = serde_json::from_str(&db.get_kv(KV_SHOWING)?).ok()?;
    if t + NEARLY_OVER >= s.until {
        return None;
    }
    let r = get(db, s.recipe)?;
    Some((s, r))
}

/// The recipe this device shows at `t`.
pub fn on(db: &Db, device_id: &str, t: i64) -> Option<(Showing, Recipe)> {
    showing(db, t).filter(|(s, _)| s.panel.as_deref().is_none_or(|p| p == device_id) && !done(db, device_id))
}

/// The page a panel with a button has of the recipe that is on, or `DONE`; nothing until it
/// has fetched it since "Show".
fn page_key(device_id: &str) -> String {
    format!("recipe.page.{device_id}")
}

const DONE: &str = "done";

/// Somebody pressed the button on the last page: this display has its normal picture again.
fn done(db: &Db, device_id: &str) -> bool {
    db.get_kv(&page_key(device_id)).as_deref() == Some(DONE)
}

/// The button on the last page. The recipe stays on for the other displays it was put on, and
/// is off altogether when there is none.
fn finish(db: &Db, s: &Showing, device_id: &str) -> Result<()> {
    db.set_kv(&page_key(device_id), DONE)?;
    if s.panel.is_some() || db.devices().iter().filter(|d| d.approved).all(|d| done(db, &d.device_id)) {
        hide(db)?;
    }
    Ok(())
}

/// What a small panel gets while a recipe is on it, and until when. `has` is the picture it
/// holds: asking for it again before the planned wake was the button, which turns the page and
/// after the last one takes the recipe off this panel (None).
pub fn small_frame(db: &Db, device_id: &str, panel: &Hung, t: i64, turns: bool, has: Option<&str>) -> Option<(Showing, Frame)> {
    let (s, r) = on(db, device_id, t)?;
    let fetched = db.get_kv(&page_key(device_id)).and_then(|v| v.parse::<usize>().ok());
    let mut page = fetched.unwrap_or(0);
    let (mut frame, count) = small(panel, &r, page, turns);
    if !turns {
        return Some((s, frame));
    }
    let button = || db.device(device_id).and_then(|d| d.next_wake).is_some_and(|w| t + NEARLY_OVER < w);
    // only once it was fetched since "Show": a panel may still hold the same recipe from before
    if fetched.is_some() && has == Some(frame.key.as_str()) && button() {
        page += 1;
        if page >= count {
            return match finish(db, &s, device_id) {
                Ok(()) => None,
                Err(_) => Some((s, frame)),
            };
        }
        frame = small(panel, &r, page, turns).0;
    }
    let _ = db.set_kv(&page_key(device_id), &page.to_string());
    Some((s, frame))
}

/// A page of the recipe as a small panel's frame, and how many pages it has there.
pub fn small(panel: &Hung, r: &Recipe, page: usize, turns: bool) -> (Frame, usize) {
    let mut count = 1;
    let inks = panel.panel.inks;
    let img = board::scaled(panel.w(), panel.h(), panel.panel.scale, |w, h| {
        let (img, n) = draw(w, h, &inks.look(), r, page, turns);
        count = n;
        img
    });
    let bytes = panel.pack(&inks.quantize(&img, inks.pure, false));
    let sha = sha1_smol::Sha1::from(&bytes).digest().to_string()[..16].to_string();
    (Frame { key: format!("rc{VERSION}-{sha}"), bytes, bits: inks.bits }, count)
}

/// The recipe for the large frame, as ink indices seen on the wall.
pub fn large(sc: &Sched, r: &Recipe) -> GrayImage {
    let (w, h) = sc.s.display.logical_size();
    let m = &sc.s.tone.measured;
    let look = Look { black: m[0], white: m[1], accent: m[4], ..crate::inks::SPECTRA6.look() };
    crate::render::quantize(&draw(w, h, &look, r, 0, false).0, m, false)
}

// -- drawing ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    Dot,
    Number(usize),
    Heading,
}

/// An ingredient or a step, wrapped for its column.
struct Item {
    mark: Mark,
    lines: Vec<String>,
}

/// Leading "- ", "• ", "* ", and for steps "3. " or "3) ": the drawing brings its own.
fn unmarked(l: &str, numbered: bool) -> &str {
    let l = l.trim_start_matches(['-', '•', '*', '–']).trim_start();
    if numbered {
        let rest = l.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() < l.len() {
            if let Some(r) = rest.strip_prefix(['.', ')']).filter(|r| r.starts_with(' ')) {
                return r.trim_start();
            }
        }
    }
    l
}

/// By words into lines of `max_w`; a word longer than a line is broken, nothing is left out.
fn wrap(pen: &Pen, bold: bool, size: f32, text: &str, max_w: f32) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let longer = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if pen.width(bold, size, &longer) <= max_w {
            cur = longer;
            continue;
        }
        if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        for ch in word.chars() {
            cur.push(ch);
            if cur.chars().count() > 1 && pen.width(bold, size, &cur) > max_w {
                cur.pop();
                out.push(std::mem::replace(&mut cur, ch.to_string()));
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn items(pen: &Pen, text: &str, numbered: bool, size: f32, w: f32) -> Vec<Item> {
    let rows: Vec<&str> = text.lines().map(|l| unmarked(l, numbered)).filter(|l| !l.is_empty()).collect();
    let steps = rows.iter().filter(|l| !l.ends_with(':')).count();
    let mut n = 0;
    rows.iter()
        .map(|l| {
            let mark = if l.ends_with(':') {
                Mark::Heading
            } else if !numbered {
                Mark::Dot
            } else if steps < 2 {
                Mark::None
            } else {
                n += 1;
                Mark::Number(n)
            };
            let heading = mark == Mark::Heading;
            Item { mark, lines: wrap(pen, heading, size, l, w - indent(mark, size)) }
        })
        .collect()
}

/// Where an item's text starts, beside its mark.
fn indent(mark: Mark, size: f32) -> f32 {
    match mark {
        Mark::None | Mark::Heading => 0.0,
        Mark::Dot => size * 0.7,
        Mark::Number(_) => size * 1.5,
    }
}

fn line_h(size: f32) -> f32 {
    (size * 1.25).round()
}

fn gap(size: f32, numbered: bool) -> f32 {
    (size * if numbered { 0.45 } else { 0.2 }).round()
}

fn height(items: &[Item], size: f32, gap: f32) -> f32 {
    let n: usize = items.iter().map(|i| i.lines.len()).sum();
    n as f32 * line_h(size) + gap * items.len().saturating_sub(1) as f32
}

/// A piece of an item on a page: its lines from … to.
type Piece = (usize, usize, usize);

/// Splits a column into pages of `room`: between items where it can, within one that is longer
/// than what is left of a fresh page. A heading never stands alone at the bottom.
fn paginate(items: &[Item], size: f32, gap: f32, room: f32) -> Vec<Vec<Piece>> {
    let lh = line_h(size);
    let fits = |h: f32| (h / lh).floor().max(0.0) as usize;
    let mut pages: Vec<Vec<Piece>> = vec![vec![]];
    let mut used = 0.0;
    for (i, it) in items.iter().enumerate() {
        let n = it.lines.len();
        let before = if used > 0.0 { gap } else { 0.0 };
        // a heading needs what follows: all of it, as it moves whole, or the first line of an
        // item longer than a page
        let with = match items.get(i + 1).filter(|_| it.mark == Mark::Heading) {
            Some(next) => {
                let whole = (n + next.lines.len()) as f32 * lh + gap;
                if whole <= room { whole } else { (n + 1) as f32 * lh + gap }
            }
            None => n as f32 * lh,
        };
        if used > 0.0 && used + before + with > room {
            pages.push(vec![]);
            used = 0.0;
        } else {
            used += before;
        }
        let mut from = 0;
        while from < n {
            let to = n.min(from + fits(room - used).max(1));
            pages.last_mut().expect("starts with one").push((i, from, to));
            used += (to - from) as f32 * lh;
            from = to;
            if from < n {
                pages.push(vec![]);
                used = 0.0;
            }
        }
    }
    pages
}

fn draw_column(pen: &mut Pen, lk: &Look, items: &[Item], page: &[Piece], size: f32, gap: f32, x: f32, top: f32) {
    let lh = line_h(size);
    let mut y = top;
    for (k, (i, from, to)) in page.iter().enumerate() {
        let it = &items[*i];
        if k > 0 {
            y += gap;
        }
        let base = y + size * 0.95;
        if *from == 0 {
            match it.mark {
                Mark::Dot => {
                    let s = (size * 0.24).round() as i32;
                    pen.rect(x as i32, (base - size * 0.26) as i32 - s / 2, s, s, lk.accent);
                }
                Mark::Number(n) => {
                    pen.text(true, size, x, base, lk.accent, &n.to_string());
                }
                Mark::None | Mark::Heading => {}
            }
        }
        for (r, l) in it.lines[*from..*to].iter().enumerate() {
            pen.text(it.mark == Mark::Heading, size, x + indent(it.mark, size), base + r as f32 * lh, lk.black, l);
        }
        y += (to - from) as f32 * lh;
    }
}

/// Where things go at one type size.
struct Plan {
    size: f32,
    left: Vec<Item>,
    right: Vec<Item>,
    left_pages: Vec<Vec<Piece>>,
    right_pages: Vec<Vec<Piece>>,
    /// Columns of ingredients: this many of `left_pages` side by side.
    across: usize,
    /// How far the second of them is from the first.
    step: f32,
    /// x and top of the steps
    at: (f32, f32),
}

impl Plan {
    fn pages(&self) -> usize {
        self.left_pages.len().div_ceil(self.across).max(self.right_pages.len())
    }
}

/// The ingredients beside the steps: in how many columns, and how much of the width they may
/// take. Which is best depends on the recipe (one long ingredient makes the column wide, many
/// short ones make it long), so they are tried. The first is the calm one a short recipe gets.
const SPLITS: [(usize, f32); 6] = [(1, 0.36), (1, 0.3), (1, 0.24), (2, 0.5), (2, 0.42), (2, 0.34)];

/// Lying: ingredients left, no wider than they need, and steps right. Upright: ingredients
/// above in two columns, steps below.
fn plan(pen: &Pen, r: &Recipe, size: f32, (x, y, w, h): (f32, f32, f32, f32), between: f32, (across, most): (usize, f32)) -> Plan {
    let (gl, gr) = (gap(size, false), gap(size, true));
    let both = !r.ingredients.is_empty() && !r.steps.is_empty();
    if w > h || !both {
        let inner = (across - 1) as f32 * between;
        let lw = if !both {
            (w - inner) / across as f32
        } else {
            let widest = r.ingredients.lines().map(|l| pen.width(l.ends_with(':'), size, l)).fold(0.0, f32::max) + indent(Mark::Dot, size);
            widest.ceil().min(((w - 2.0 * between) * most - inner) / across as f32).max(w * 0.2 / across as f32)
        };
        let rx = if !both { x } else { x + lw * across as f32 + inner + 2.0 * between };
        let left = items(pen, &r.ingredients, false, size, lw);
        let right = items(pen, &r.steps, true, size, x + w - rx);
        let (left_pages, right_pages) = (paginate(&left, size, gl, h), paginate(&right, size, gr, h));
        return Plan { size, left, right, left_pages, right_pages, across, step: lw + between, at: (rx, y) };
    }
    let half = (w - between) / 2.0;
    let left = items(pen, &r.ingredients, false, size, half);
    let right = items(pen, &r.steps, true, size, w);
    // as low as two columns get, but never more than half the page
    let most = h * 0.5;
    let mut lh = (height(&left, size, gl) / 2.0).min(most);
    while lh < most && paginate(&left, size, gl, lh).len() > 2 {
        lh = (lh + size / 2.0).min(most);
    }
    let top = y + lh + 2.0 * between;
    let (left_pages, right_pages) = (paginate(&left, size, gl, lh), paginate(&right, size, gr, y + h - top));
    Plan { size, left, right, left_pages, right_pages, across: 2, step: half + between, at: (x, top) }
}

/// The best way to divide the page at one type size: the fewest pages.
fn best(pen: &Pen, r: &Recipe, size: f32, body: (f32, f32, f32, f32), between: f32) -> Plan {
    // upright, and with ingredients or steps alone, there is one way
    let one = body.2 <= body.3 || r.ingredients.is_empty() || r.steps.is_empty();
    let mut out = plan(pen, r, size, body, between, SPLITS[0]);
    for split in SPLITS.into_iter().skip(1).take(if one { 0 } else { SPLITS.len() }) {
        if out.pages() == 1 {
            break;
        }
        let p = plan(pen, r, size, body, between, split);
        if p.pages() < out.pages() {
            out = p;
        }
    }
    out
}

/// The largest type from `least` to `max` at which everything is on one page, if any is.
fn one_page(pen: &Pen, r: &Recipe, (least, max): (f32, f32), body: (f32, f32, f32, f32), between: f32) -> Option<Plan> {
    let fits = |size: f32| Some(best(pen, r, size, body, between)).filter(|p| p.pages() == 1);
    if let Some(p) = fits(max) {
        return Some(p);
    }
    let mut found = fits(least)?;
    let (mut low, mut high) = (least, max);
    while high - low > 1.0 {
        let mid = ((low + high) / 2.0).round();
        match fits(mid) {
            Some(p) => (found, low) = (p, mid),
            None => high = mid,
        }
    }
    Some(found)
}

/// The head: title, what it says about servings and time, a line.
struct Head {
    title: f32,
    small: f32,
    /// Baselines of the title, of the note, and the line's top.
    title_y: f32,
    note_y: f32,
    line_y: f32,
    /// The note stands at the right beside the title.
    beside: bool,
    /// Where the recipe starts.
    top: f32,
}

impl Head {
    /// `low`: smaller and with the note beside the title, for a recipe that needs the room.
    fn new(pen: &Pen, r: &Recipe, w: f32, short: f32, low: bool) -> Head {
        let m = (short / 20.0).round();
        let mut title = (short / 11.5).round().min(96.0);
        let mut small = (short / 21.0).round().clamp(20.0, 48.0);
        if low {
            title = (title * 0.66).round();
            small = small.min((title * 0.75).round());
        }
        let title_y = m * if low { 0.35 } else { 0.6 } + title;
        let beside = low && pen.width(true, title, &r.title) + pen.width(false, small, &r.note) + m <= w - 2.0 * m;
        let note_y = if r.note.is_empty() || beside { title_y } else { title_y + small * 1.25 };
        let line_y = note_y + (title * 0.35).round();
        Head { title, small, title_y, note_y, line_y, beside, top: line_y + (m * 0.6).round() }
    }
}

/// The day's recipe as a tile of the large frame's column, laid out for a width. Part of the
/// column's picture: bump `info::VERSION` when this changes, not the one here.
pub struct Short {
    size: f32,
    title: Vec<String>,
    note: Vec<String>,
    /// Ingredients in one column or two, whichever is lower.
    across: usize,
    left: Vec<Item>,
    left_pages: Vec<Vec<Piece>>,
    left_h: f32,
    step: f32,
    steps: Vec<Item>,
    /// The line that says where the steps are when they found no room.
    hint: Vec<String>,
    pub height: f32,
}

const SHORT_LABEL: f32 = 24.0;
const SHORT_TITLE: f32 = 34.0;

/// `short_form` at this size: the dish alone, where not even its ingredients have room.
pub const NAME_ONLY: f32 = 0.0;

/// `steps`: the whole recipe; `cut`: it should be, but there is no room for the steps.
pub fn short_form(pen: &Pen, r: &Recipe, w: f32, size: f32, steps: bool, cut: bool) -> Short {
    let name_only = size == NAME_ONLY;
    let size = if name_only { 20.0 } else { size };
    let ingredients = if name_only { "" } else { r.ingredients.as_str() };
    let g = gap(size, false);
    let title = wrap(pen, true, SHORT_TITLE, &r.title, w);
    let note = wrap(pen, false, SHORT_LABEL, &r.note, w);
    let one = items(pen, ingredients, false, size, w);
    let half = (w - size) / 2.0;
    let two = items(pen, ingredients, false, size, half);
    let one_h = height(&one, size, g);
    let mut two_h = (height(&two, size, g) / 2.0).ceil();
    while two_h < one_h && paginate(&two, size, g, two_h).len() > 2 {
        two_h += line_h(size) / 2.0;
    }
    let (across, left, left_h) = if two.len() > 3 && two_h < one_h { (2, two, two_h) } else { (1, one, one_h) };
    let left_pages = paginate(&left, size, g, left_h + 1.0);
    let steps = if steps { items(pen, &r.steps, true, size, w) } else { vec![] };
    let hint = if name_only {
        wrap(pen, false, SHORT_LABEL, &trh!("The recipe: Now › Recipes › Show", "Das Rezept: Jetzt › Rezepte › Zeigen"), w)
    } else if cut && !r.steps.is_empty() { wrap(pen, false, SHORT_LABEL, &trh!("The steps: Now › Recipes › Show", "Die Schritte: Jetzt › Rezepte › Zeigen"), w) } else { vec![] };
    let mut h = SHORT_LABEL * 1.3 + title.len() as f32 * line_h(SHORT_TITLE) + note.len() as f32 * line_h(SHORT_LABEL);
    if !left.is_empty() {
        h += size * 0.6 + left_h;
    }
    if !steps.is_empty() {
        h += size * 1.2 + height(&steps, size, gap(size, true));
    }
    if !hint.is_empty() {
        h += size * 0.6 + hint.len() as f32 * line_h(SHORT_LABEL);
    }
    Short { size, title, note, across, left, left_pages, left_h, step: half + size, steps, hint, height: h.ceil() }
}

impl Short {
    pub fn draw(&self, pen: &mut Pen, lk: &Look, x: f32, y: f32, w: f32) {
        let size = self.size;
        let mut y = y;
        let mut put = |pen: &mut Pen, bold: bool, s: f32, ink, text: &str| {
            pen.text(bold, s, x, y + s * 0.95, ink, text);
            y += line_h(s);
        };
        put(pen, false, SHORT_LABEL, lk.accent, &trh!("Cooking today", "Heute gibt’s"));
        for l in &self.title {
            put(pen, true, SHORT_TITLE, lk.black, l);
        }
        for l in &self.note {
            put(pen, false, SHORT_LABEL, lk.black, l);
        }
        if !self.left.is_empty() {
            y += size * 0.6;
            for (k, p) in self.left_pages.iter().take(self.across).enumerate() {
                draw_column(pen, lk, &self.left, p, size, gap(size, false), x + k as f32 * self.step, y);
            }
            y += self.left_h;
        }
        if !self.steps.is_empty() {
            pen.rect(x as i32, (y + size * 0.55) as i32, w as i32, 2, lk.black);
            y += size * 1.2;
            let all: Vec<Piece> = self.steps.iter().enumerate().map(|(i, it)| (i, 0, it.lines.len())).collect();
            draw_column(pen, lk, &self.steps, &all, size, gap(size, true), x, y);
        }
        if !self.hint.is_empty() {
            y += size * 0.6;
            for l in &self.hint {
                pen.text(false, SHORT_LABEL, x, y + SHORT_LABEL * 0.95, lk.black, l);
                y += line_h(SHORT_LABEL);
            }
        }
    }
}

/// One page of a recipe, and how many it has. `turns`: the display's button turns pages, so
/// the type stays readable; without it everything goes on one page as long as that is possible.
pub fn draw(w: u32, h: u32, lk: &Look, r: &Recipe, page: usize, turns: bool) -> (RgbImage, usize) {
    let mut img = RgbImage::from_pixel(w, h, Rgb(lk.white));
    let mut pen = Pen::new(&mut img);
    let (wf, hf) = (w as f32, h as f32);
    let short = wf.min(hf);
    let m = (short / 20.0).round();
    let between = m * 0.8;

    let max = (short / 15.0).round();
    let min = (short / 24.0).round().clamp(20.0, 32.0);
    // where nobody can turn a page, smaller type is better than a missing step
    let least = if turns { min } else { (min * 0.7).round() };
    let (high, low) = (Head::new(&pen, r, wf, short, false), Head::new(&pen, r, wf, short, true));
    // the line at the bottom that says what the button does
    let foot = (high.small * 0.9).round();
    let alone = if turns { foot * 1.7 } else { m * 0.6 };
    let body = |head: &Head, foot: f32| (m, head.top, wf - 2.0 * m, hf - head.top - foot);
    // type that reads well from the stove; below it the head gives up some of its room
    let easy = (short / 30.0).round().max(min);
    let (head, p) = match one_page(&pen, r, (easy, max), body(&high, alone), between) {
        Some(p) => (high, p),
        None => {
            let p = one_page(&pen, r, (least, max), body(&low, alone), between);
            let p = p.unwrap_or_else(|| best(&pen, r, least, body(&low, foot * 1.7), between));
            (low, p)
        }
    };
    let top = head.top;
    let room = if head.beside { wf - 3.0 * m - pen.width(false, head.small, &r.note) } else { wf - 2.0 * m };
    pen.text_fit(true, head.title, m, head.title_y, room, lk.black, &r.title);
    if head.beside {
        let nw = pen.width(false, head.small, &r.note);
        pen.text(false, head.small, wf - m - nw, head.note_y, lk.black, &r.note);
    } else if !r.note.is_empty() {
        pen.text_fit(false, head.small, m, head.note_y, wf - 2.0 * m, lk.black, &r.note);
    }
    pen.rect(m as i32, head.line_y as i32, (wf - 2.0 * m) as i32, (short / 160.0).round() as i32, lk.black);
    let count = p.pages();
    let page = page.min(count - 1);
    let (rx, ry) = p.at;
    // a column that ends before the other keeps its last page
    let left = page.min(p.left_pages.len().div_ceil(p.across) - 1) * p.across;
    for (k, pieces) in p.left_pages[left..].iter().take(p.across).enumerate() {
        draw_column(&mut pen, lk, &p.left, pieces, p.size, gap(p.size, false), m + k as f32 * p.step, top);
    }
    let right = &p.right_pages[page.min(p.right_pages.len() - 1)];
    draw_column(&mut pen, lk, &p.right, right, p.size, gap(p.size, true), rx, ry);
    if !p.left.is_empty() && !p.right.is_empty() {
        let thin = ((short / 240.0).round() as i32).max(1);
        if ry > top {
            pen.rect(m as i32, (ry - between) as i32, (wf - 2.0 * m) as i32, thin, lk.black);
        } else {
            pen.rect((rx - between) as i32, top as i32, thin, (hf - top - if count > 1 { foot * 1.7 } else { alone }) as i32, lk.black);
        }
    }
    if count > 1 || turns {
        let n = page + 1;
        let text = if turns && count == 1 {
            trh!("Button: back to the picture", "Knopf: zurück zum Bild")
        } else if turns && n == count {
            trh!("Page {n} of {count} · button: back to the picture", "Seite {n} von {count} · Knopf: zurück zum Bild")
        } else if turns {
            trh!("Page {n} of {count} · button: next page", "Seite {n} von {count} · Knopf: weiterblättern")
        } else {
            trh!("Too long for this display: the rest is in the app", "Zu lang für dieses Display: Der Rest steht in der App")
        };
        let tw = pen.width(false, foot, &text);
        pen.text(false, foot, wf - m - tw, hf - foot * 0.5, lk.black, &text);
    }
    (img, count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::{E1001, E1002, PIC_KINDLE_HD};

    fn short() -> Recipe {
        Recipe {
            id: 1,
            title: "Pfannkuchen".into(),
            note: "4 Portionen · 30 Minuten".into(),
            ingredients: "250 g Mehl\n½ l Milch\n3 Eier\n1 Prise Salz\nButter zum Braten".into(),
            steps: "Mehl, Milch, Eier und Salz glatt rühren.\nDen Teig 15 Minuten ruhen lassen.\nIn heißer Butter portionsweise goldbraun braten.".into(),
            source: String::new(),
            updated: 0,
        }
    }

    fn long() -> Recipe {
        let step = |i: usize| format!("Schritt {i}: Die Zwiebeln und das Gemüse fein würfeln, in etwas Öl anschwitzen und unter Rühren zehn Minuten garen, bis alles weich ist.");
        Recipe {
            id: 2,
            title: "Lasagne mit Rinderhackfleischbällchen".into(),
            note: "6 Portionen · 2 Stunden · 180 °C Ober-/Unterhitze".into(),
            ingredients: format!("Für die Soße:\n{}\nFür die Béchamel:\n50 g Butter\n50 g Mehl\n700 ml Milch", (1..14).map(|i| format!("{i}00 g Zutat Nummer {i}")).collect::<Vec<_>>().join("\n")),
            steps: (1..15).map(step).collect::<Vec<_>>().join("\n"),
            source: String::new(),
            updated: 0,
        }
    }

    /// A short recipe is one page everywhere, a long one turns on a panel with a button, and
    /// the large frame holds it whole.
    #[test]
    fn pages_only_where_needed() {
        for panel in [&E1002, &E1001] {
            for mount in crate::settings::MOUNTS {
                let hung = Hung::new(panel, mount);
                assert_eq!(small(&hung, &short(), 0, true).1, 1, "{mount}");
                let (first, n) = small(&hung, &long(), 0, true);
                assert!((2..=5).contains(&n), "{mount}: {n} pages");
                assert_ne!(first.key, small(&hung, &long(), 1, true).0.key);
            }
        }
        let lk = E1002.inks.look();
        assert_eq!(draw(2560, 1440, &lk, &long(), 0, false).1, 1);
        assert_eq!(draw(1440, 2560, &lk, &long(), 0, false).1, 1);
        assert_eq!(small(&Hung::flat(&PIC_KINDLE_HD), &short(), 0, false).1, 1);
    }

    /// Two recipes in one, 36 ingredients: too long for one column of them, so they get two.
    #[test]
    fn many_ingredients_still_fit_the_large_frame() {
        let r = Recipe { ingredients: (1..37).map(|i| format!("{i}00 g Zutat Nummer {i}")).collect::<Vec<_>>().join("\n"), ..long() };
        assert_eq!(draw(2560, 1440, &E1002.inks.look(), &r, 0, false).1, 1);
    }

    fn db() -> Db {
        let dir = std::env::temp_dir().join(format!("rahmen-recipes-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        Db::open(&dir.join("rahmen.db")).unwrap()
    }

    /// An export comes back whole, and a second time adds nothing.
    #[test]
    fn an_export_comes_back() {
        let a = db();
        save(&a, None, Input { title: Some("Tee".into()), steps: Some("Ziehen lassen.".into()), source: Some("https://www.chefkoch.de/rezepte/1/Tee.html".into()), ..Default::default() }).unwrap();
        save(&a, None, Input { title: Some("Brot".into()), ingredients: Some("Mehl\nWasser".into()), ..Default::default() }).unwrap();
        let out: Vec<serde_json::Value> = list(&a).iter().map(|r| serde_json::to_value(r).unwrap()).collect();
        let b = db();
        assert_eq!(add(&b, &out), Added { added: 2, skipped: 0, errors: vec![] });
        let texts = |d: &Db| list(d).into_iter().map(|r| (r.title, r.note, r.ingredients, r.steps, r.source)).collect::<Vec<_>>();
        assert_eq!(texts(&a), texts(&b));
        assert_eq!(add(&b, &out).skipped, 2);
        // another program's recipe; something else; a source that is no recipe page is left out
        let other = [
            serde_json::json!({ "@type": "Recipe", "name": "Suppe", "recipeIngredient": ["1 Zwiebel"], "recipeInstructions": "Kochen." }),
            serde_json::json!({ "title": "Leer" }),
            serde_json::json!("x"),
            serde_json::json!({ "title": "Link", "steps": "a", "source": "javascript:alert(1)" }),
        ];
        let r = add(&b, &other);
        assert_eq!((r.added, r.errors.len()), (2, 2), "{r:?}");
        assert!(list(&b).iter().any(|r| r.title == "Link" && r.source.is_empty()));
    }

    /// A heading goes with the whole item after it, which would move on without it.
    #[test]
    fn a_heading_keeps_its_item() {
        let it = |mark, n: usize| Item { mark, lines: vec!["x".into(); n] };
        let items = [it(Mark::Dot, 2), it(Mark::Heading, 1), it(Mark::Dot, 3)];
        let pages = paginate(&items, 20.0, 5.0, line_h(20.0) * 5.0);
        assert_eq!(pages, vec![vec![(0, 0, 2)], vec![(1, 0, 1), (2, 0, 3)]]);
    }

    #[test]
    fn a_day_has_one_dish() {
        let d = db();
        let day = |s: &str| s.parse::<chrono::NaiveDate>().unwrap();
        let a = save(&d, None, Input { title: Some("A".into()), steps: Some("a".into()), ..Default::default() }).unwrap();
        let b = save(&d, None, Input { title: Some("B".into()), steps: Some("b".into()), ..Default::default() }).unwrap();
        plan_day(&d, day("2027-01-02"), Some(a.id)).unwrap();
        plan_day(&d, day("2027-01-02"), Some(b.id)).unwrap();
        plan_day(&d, day("2027-01-03"), Some(a.id)).unwrap();
        assert_eq!(of_day(&d, day("2027-01-02")).unwrap().title, "B");
        assert_eq!(planned(&d, day("2027-01-03")).len(), 1);
        plan_day(&d, day("2027-01-02"), None).unwrap();
        assert!(of_day(&d, day("2027-01-02")).is_none());
        delete(&d, a.id);
        assert!(planned(&d, day("2027-01-01")).is_empty());
    }

    /// Every line of a long recipe is on exactly one page.
    #[test]
    fn nothing_is_lost_between_pages() {
        let mut img = RgbImage::new(1, 1);
        let pen = Pen::new(&mut img);
        for room in [30.0, 100.0, 260.0, 1000.0] {
            let all = items(&pen, &long().steps, true, 20.0, 300.0);
            let pages = paginate(&all, 20.0, 9.0, room);
            let mut seen: Vec<usize> = vec![0; all.len()];
            for (i, from, to) in pages.iter().flatten() {
                assert_eq!(seen[*i], *from);
                seen[*i] = *to;
            }
            assert!(all.iter().zip(&seen).all(|(it, n)| it.lines.len() == *n));
        }
        let word = "Donaudampfschifffahrtsgesellschaftskapitän";
        let broken = wrap(&pen, false, 20.0, word, 100.0);
        assert!(broken.len() > 1 && broken.concat() == word);
    }

    #[test]
    fn marks_people_type_are_not_doubled() {
        assert_eq!(unmarked("- 200 g Mehl", false), "200 g Mehl");
        assert_eq!(unmarked("3. Rühren", true), "Rühren");
        assert_eq!(unmarked("12) Backen", true), "Backen");
        // amounts stay
        assert_eq!(unmarked("200 g Mehl unterheben", true), "200 g Mehl unterheben");
        assert_eq!(unmarked("1.5 l Wasser aufkochen", true), "1.5 l Wasser aufkochen");
    }

    /// Example pictures: `cargo test --release recipe_examples -- --ignored` (into RAHMEN_OUT).
    #[test]
    #[ignore]
    fn recipe_examples() {
        let out = std::path::PathBuf::from(std::env::var("RAHMEN_OUT").expect("RAHMEN_OUT"));
        let lk = E1002.inks.look();
        for (name, r) in [("short", short()), ("long", long())] {
            for (w, h, turns) in [(800, 480, true), (480, 800, true), (800, 480, false), (2560, 1440, false), (1440, 2560, false)] {
                let n = draw(w, h, &lk, &r, 0, turns).1;
                for p in 0..n {
                    draw(w, h, &lk, &r, p, turns).0.save(out.join(format!("{name}-{w}x{h}-{turns}-{p}.png"))).unwrap();
                }
            }
        }
    }
}
