//! Drawing tiles on a small panel: a board of tiles, or a strip of them under a photo.
//!
//! One vocabulary for every sender: a tile says what it holds (`tiles.rs`), this file decides how
//! it looks. A panel standing upright gets the same tiles in fewer columns. Drawn in the six pure ink colours without smoothing, so nothing needs dithering and
//! text stays sharp. Nothing here moves with the clock alone: the same tiles give the same
//! picture, and a panel that wakes to unchanged tiles does not refresh.

use chrono::TimeZone;
use chrono_tz::Tz;
use image::{Rgb, RgbImage};

use crate::i18n::{self, Lang};
use crate::info::{self, Pen};
use crate::inks::{Fill, Look};
use crate::tiles::{Body, Good, Line, State, Tile};

/// Bump when drawing changes, so cached pictures are made again.
pub const VERSION: u32 = 1;
/// Tiles a board shows at most, and a strip under a photo.
pub const MAX_BOARD: usize = 6;
pub const MAX_STRIP: usize = 3;
/// With a lead tile (#51): the lead and up to four beside or below it.
pub const MAX_LEAD: usize = 5;
/// The height of a number, a status or a text stacked beside a lead.
const SMALL: i32 = 104;

/// One place on a page: the tile, or only its key while nobody has filled it yet.
#[derive(Clone, Copy)]
pub struct Slot<'a> {
    pub key: &'a str,
    pub tile: Option<&'a Tile>,
}

/// `1284.0` → `1 284`, `7.26` → `7.3`.
pub fn number(value: f64) -> String {
    if value.fract().abs() >= 1e-9 && value.abs() < 100.0 {
        return format!("{value:.1}");
    }
    let v = value.round() as i64;
    let digits = v.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    if v < 0 {
        out.insert(0, '−');
    }
    out
}

fn with_unit(value: f64, unit: &str) -> String {
    if unit.is_empty() { number(value) } else { format!("{} {unit}", number(value)) }
}

/// "Tue 14:30" in the household's language and time zone.
fn day_time(at: i64, tz: Tz) -> String {
    match tz.timestamp_opt(at, 0).single() {
        Some(t) => format!("{} {}", info::weekday_short(t.date_naive(), i18n::household()), t.format("%H:%M")),
        None => String::new(),
    }
}

/// The change of a number against the value before: direction, text, and whether it is good news.
fn change(value: f64, unit: &str, good: Good, history: &[f64]) -> Option<(bool, String, Option<bool>)> {
    let before = *history.len().checked_sub(2).and_then(|i| history.get(i))?;
    let diff = value - before;
    if diff.abs() < 1e-9 {
        return None;
    }
    // counts change by a number of things, everything else by a share
    let count = unit.is_empty() && value.fract() == 0.0 && before.fract() == 0.0;
    let text = if count || before == 0.0 { with_unit(diff.abs(), unit) } else { format!("{:.1} %", (diff / before * 100.0).abs()) };
    let news = match good {
        Good::Up => Some(diff > 0.0),
        Good::Down => Some(diff < 0.0),
        Good::None => None,
    };
    Some((diff > 0.0, text, news))
}

/// Filled triangle pointing up or down, `size` wide, its top edge at `y`.
fn arrow(pen: &mut Pen, x: i32, y: i32, size: i32, up: bool, color: [u8; 3]) {
    let rows = size * 7 / 8;
    for row in 0..rows {
        let half = if up { (row + 1) * size / (2 * rows) } else { (rows - row) * size / (2 * rows) };
        pen.rect(x + size / 2 - half, y + row, 2 * half, 1, color);
    }
}

/// `text` cut to `max_w` with "…".
fn clip(pen: &Pen, bold: bool, size: f32, text: &str, max_w: f32) -> String {
    if pen.width(bold, size, text) <= max_w {
        return text.to_string();
    }
    let mut cut: String = text.to_string();
    while !cut.is_empty() && pen.width(bold, size, &format!("{cut}…")) > max_w {
        cut.pop();
    }
    format!("{}…", cut.trim_end())
}

/// Sizes that depend on how much room a tile has.
struct Fit {
    label: f32,
    big: f32,
    body: f32,
}

fn fit(w: i32, h: i32) -> Fit {
    // very short: four tiles stacked beside a lead under a title and a footer (#51)
    if h < 120 {
        Fit { label: 18.0, big: 40.0, body: 18.0 }
    } else if w < 300 || h < 170 {
        // narrow, or a short tile stacked beside a lead
        Fit { label: 20.0, big: 50.0, body: 20.0 }
    } else if h > 250 {
        Fit { label: 28.0, big: 96.0, body: 28.0 }
    } else {
        Fit { label: 24.0, big: 68.0, body: 23.0 }
    }
}

/// The inside of a status box: the colour on Spectra 6; on black and white solid, hatched or
/// left empty, so OK, warning and problem still look different.
fn mark(pen: &mut Pen, lk: &Look, (x, y, s): (i32, i32, i32), color: [u8; 3], fill: Fill) {
    match fill {
        Fill::Solid => pen.rect(x, y, s, s, color),
        Fill::Outline => pen.rect(x, y, s, s, lk.white),
        Fill::Half => {
            pen.rect(x, y, s, s, lk.white);
            pen.rect(x, y, s / 2, s, color);
        }
        Fill::Hatched => {
            pen.rect(x, y, s, s, lk.white);
            for dy in 0..s {
                for dx in 0..s {
                    if (dx + dy) % 6 < 2 {
                        pen.rect(x + dx, y + dy, 1, 1, color);
                    }
                }
            }
        }
    }
}

/// Colour and fill of a state in this look.
fn style(lk: &Look, state: State) -> ([u8; 3], Fill) {
    match state {
        State::Ok => (lk.good, lk.good_fill),
        State::Warning => (lk.warn, lk.warn_fill),
        State::Problem => (lk.bad, lk.bad_fill),
        State::Busy => (lk.busy, lk.busy_fill),
    }
}

/// A state as a box of `s` pixels with its top left at `(x, y)`. Yellow is faint on white:
/// every state gets a black frame.
fn framed(pen: &mut Pen, lk: &Look, (x, y, s): (i32, i32, i32), state: State) {
    let (color, fill) = style(lk, state);
    pen.rect(x, y, s, s, lk.black);
    mark(pen, lk, (x + 3, y + 3, s - 6), color, fill);
}

/// Widths of the cell columns of `lines`: the same position is the same column (#51).
fn columns(pen: &Pen, size: f32, mark_s: i32, lines: &[Line]) -> Vec<f32> {
    let mut cols: Vec<f32> = vec![];
    for line in lines {
        let Line::Row(r) = line else { continue };
        for (c, cell) in r.cells.iter().enumerate() {
            let m = if cell.state.is_some() { mark_s as f32 } else { 0.0 };
            let v = if cell.value.is_empty() { 0.0 } else { pen.width(false, size, &cell.value) };
            let cw = m + v + if m > 0.0 && v > 0.0 { 6.0 } else { 0.0 };
            if cols.len() <= c {
                cols.push(0.0);
            }
            cols[c] = cols[c].max(cw);
        }
    }
    cols
}

/// One tile in the rectangle `(x, y, w, h)`.
fn draw_tile(pen: &mut Pen, lk: &Look, slot: &Slot, (x, y, w, h): (i32, i32, i32, i32), now: i64, tz: Tz) {
    draw_tile_at(pen, lk, slot, (x, y, w, h), fit(w, h), now, tz);
}

/// Sizes of a tile in the large frame's column (#68): its text as large as the column's own.
const COLUMN: Fit = Fit { label: 26.0, big: 72.0, body: 28.0 };
/// Lines of a list in the column; more are counted in the last one.
pub const COLUMN_LINES: usize = 8;

/// The height a tile needs in the large frame's column at width `w`, so all of it shows
/// (a list up to `COLUMN_LINES` lines).
pub fn column_height(pen: &Pen, tile: &Tile, w: i32, now: i64) -> i32 {
    let f = COLUMN;
    let head = f.label + 12.0;
    let line_h = f.body * 1.32;
    let stale = if tile.stale(now) { f.body + 6.0 } else { 0.0 };
    let body = match &tile.body {
        Body::Number { .. } => f.big * 0.98 + f.body + 14.0,
        Body::List { lines } => 10.0 + lines.len().clamp(1, COLUMN_LINES) as f32 * line_h,
        Body::Status { text, .. } => {
            let k = if text.is_empty() { 0 } else { pen.wrap(false, f.body, text, w as f32, 3).len() };
            f.big * 0.55 + 12.0 + 6.0 + k as f32 * line_h
        }
        Body::Text { text } => {
            let size = f.body * 1.25;
            10.0 + pen.wrap(true, size, text, w as f32, 4).len().max(1) as f32 * size * 1.3
        }
    };
    (head + body + stale + 14.0).ceil() as i32
}

/// A tile in the large frame's column, in the rectangle `column_height` asked for.
pub fn draw_in_column(pen: &mut Pen, lk: &Look, tile: &Tile, rect: (i32, i32, i32, i32), now: i64, tz: Tz) {
    draw_tile_at(pen, lk, &Slot { key: &tile.key, tile: Some(tile) }, rect, COLUMN, now, tz);
}

fn draw_tile_at(pen: &mut Pen, lk: &Look, slot: &Slot, (x, y, w, h): (i32, i32, i32, i32), f: Fit, now: i64, tz: Tz) {
    let (left, bottom) = (x as f32, y + h);
    let label_y = y as f32 + f.label + 12.0;
    let Some(tile) = slot.tile else {
        // on the page, but nobody has filled it yet
        let key = clip(pen, false, f.label, slot.key, w as f32);
        pen.text(false, f.label, left, label_y, lk.black, &key);
        pen.text(true, f.big, left, label_y + f.big, lk.black, "–");
        return;
    };
    let label = clip(pen, false, f.label, &tile.label, w as f32);
    pen.text(false, f.label, left, label_y, lk.black, &label);
    // an old tile says so in its last line, in red
    let stale = tile.stale(now).then(|| {
        let when = day_time(tile.updated, tz);
        match i18n::household() {
            Lang::De => format!("von {when}"),
            Lang::En => format!("from {when}"),
        }
    });
    let foot_y = (bottom - 12) as f32;
    let body_bottom = if stale.is_some() { foot_y - f.body - 6.0 } else { foot_y };
    if let Some(s) = &stale {
        pen.text(true, f.body, left, foot_y, lk.stale, s);
    }
    let line_h = f.body * 1.32;
    let body_top = label_y + 10.0;
    let lines_fit = (((body_bottom - body_top) / line_h).floor() as usize).max(1);

    match &tile.body {
        Body::Number { value, unit, good, history, state } => {
            let bars_w = if history.len() >= 2 { (w as f32 * 0.36) as i32 } else { 0 };
            let value_y = label_y + f.big * 0.98;
            // a state stands as a box before the value
            let shift = match state {
                Some(st) => {
                    let s = (f.big * 0.5) as i32;
                    framed(pen, lk, (x, (value_y - f.big * 0.62) as i32, s), *st);
                    s + 14
                }
                None => 0,
            };
            pen.text_fit(true, f.big, left + shift as f32, value_y, (w - bars_w - 14 - shift) as f32, lk.black, &with_unit(*value, unit));
            if stale.is_none() {
                if let Some((up, text, news)) = change(*value, unit, *good, history) {
                    let color = match news {
                        Some(true) => lk.good,
                        Some(false) => lk.bad,
                        None => lk.black,
                    };
                    let a = (f.body * 0.85) as i32;
                    let cy = (value_y + f.body + 14.0).min(foot_y);
                    // only where it does not run into the value
                    if cy - f.body >= value_y + 2.0 {
                        arrow(pen, x, cy as i32 - a + 2, a, up, color);
                        pen.text(true, f.body, left + a as f32 + 8.0, cy, color, &text);
                    }
                }
            }
            // course: bars on the right, the newest one black
            if bars_w > 0 {
                let (bar, gap) = (6, 3);
                let shown = &history[history.len().saturating_sub((bars_w / (bar + gap)) as usize)..];
                let (lo, hi) = shown.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
                let (top, base) = (label_y as i32 + 14, bottom - 14);
                let bars_h = (base - top).clamp(20, 110);
                for (n, v) in shown.iter().enumerate() {
                    let share = if hi > lo { (v - lo) / (hi - lo) } else { 0.5 };
                    let bh = 8 + (share * (bars_h - 8) as f64) as i32;
                    let bx = x + w - (shown.len() - n) as i32 * (bar + gap);
                    pen.rect(bx, base - bh, bar, bh, if n + 1 == shown.len() { lk.black } else { lk.accent });
                }
            }
        }
        Body::List { lines } => {
            if lines.is_empty() {
                pen.text(false, f.body, left, body_top + f.body, lk.black, "–");
            }
            // what fits; when not all do, the last place says how many more there are, and a
            // heading never stands alone at the end
            let total = lines.len();
            // with room for one line only, that line and no count
            let mut show = if total <= lines_fit { total } else { (lines_fit - 1).max(1) };
            while show > 1 && show < total && lines[show - 1].head() {
                show -= 1;
            }
            // cells as columns at the right; when the text would get too little room the
            // columns go from the right
            let mark_s = (f.body * 0.8) as i32;
            let mut cols = columns(pen, f.body, mark_s, &lines[..show]);
            const GAP: f32 = 12.0;
            // the text keeps room for about ten letters, after the deepest indent shown
            let indent = lines[..show].iter().map(|l| if let Line::Row(r) = l { r.indent } else { 0 }).max().unwrap_or(0);
            let min_text = pen.width(false, f.body, "abcdefghij") + indent as f32 * f.body * 1.1;
            while !cols.is_empty() && w as f32 - cols.iter().map(|c| c + GAP).sum::<f32>() < min_text {
                cols.pop();
            }
            let mut col_x = vec![0.0; cols.len()];
            let mut right = left + w as f32;
            for c in (0..cols.len()).rev() {
                col_x[c] = right - cols[c];
                right = col_x[c] - GAP;
            }
            for (i, line) in lines[..show].iter().enumerate() {
                let ly = body_top + f.body + i as f32 * line_h;
                match line {
                    Line::Plain(text) => {
                        let text = clip(pen, false, f.body, text, w as f32);
                        pen.text(false, f.body, left, ly, lk.black, &text);
                    }
                    Line::Row(r) => {
                        let ind = r.indent as f32 * f.body * 1.1;
                        let cells = r.cells.len().min(cols.len());
                        let end = if cells > 0 { col_x[0] - GAP } else { left + w as f32 };
                        // a row of cells only, whose cells had to go: their values as its text
                        let own = if r.text.is_empty() && cells == 0 { r.cells.iter().map(|c| c.value.as_str()).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(" ") } else { r.text.clone() };
                        let text = clip(pen, r.head, f.body, &own, end - left - ind);
                        pen.text(r.head, f.body, left + ind, ly, lk.black, &text);
                        for (c, cell) in r.cells[..cells].iter().enumerate() {
                            let mut cx = col_x[c];
                            if let Some(st) = cell.state {
                                framed(pen, lk, (cx as i32, (ly - f.body * 0.72) as i32, mark_s), st);
                                cx += mark_s as f32 + 6.0;
                            }
                            if !cell.value.is_empty() {
                                pen.text(false, f.body, cx, ly, lk.black, &cell.value);
                            }
                        }
                    }
                }
            }
            if show < total && show < lines_fit {
                let rest = total - show;
                let text = match i18n::household() {
                    Lang::De => format!("+ {rest} weitere"),
                    Lang::En => format!("+ {rest} more"),
                };
                pen.text(false, f.body, left, body_top + f.body + show as f32 * line_h, lk.accent, &text);
            }
        }
        Body::Status { state, text } => {
            let word = match (state, i18n::household()) {
                (State::Ok, _) => "OK",
                (State::Warning, Lang::De) => "Warnung",
                (State::Warning, Lang::En) => "Warning",
                (State::Problem, _) => "Problem",
                (State::Busy, Lang::De) => "Läuft",
                (State::Busy, Lang::En) => "Running",
            };
            let size = f.big * 0.55;
            let sy = label_y + size + 12.0;
            let box_s = (size * 0.78) as i32;
            framed(pen, lk, (x, sy as i32 - box_s, box_s), *state);
            pen.text(true, size, left + box_s as f32 + 12.0, sy, lk.black, word);
            let room = (((body_bottom - sy - 6.0) / line_h).floor() as usize).min(3);
            if room > 0 {
                for (i, line) in pen.wrap(false, f.body, text, w as f32, room).iter().enumerate() {
                    pen.text(false, f.body, left, sy + 8.0 + f.body + i as f32 * line_h, lk.black, line);
                }
            }
        }
        Body::Text { text } => {
            let size = f.body * 1.25;
            let lh = size * 1.3;
            let room = (((body_bottom - body_top) / lh).floor() as usize).max(1);
            for (i, line) in pen.wrap(true, size, text, w as f32, room).iter().enumerate() {
                pen.text(true, size, left, body_top + size + i as f32 * lh, lk.black, line);
            }
        }
    }
}

/// A page of tiles: title, when the newest tile changed, the tiles in a grid, a footer.
pub fn draw(w: u32, h: u32, lk: &Look, title: &str, slots: &[Slot], footer: &str, now: i64, tz: Tz) -> RgbImage {
    draw_page(w, h, lk, title, slots, footer, now, tz, false)
}

/// A place on a board: its rectangle, and whether a line parts it from the place above / left.
type Place = ((i32, i32, i32, i32), bool, bool);

/// `draw`, and with `lead` the first tile leads (#51): on a wide panel it takes the left column
/// at full height and the others stack on the right; upright it is twice as high at the top.
#[allow(clippy::too_many_arguments)]
pub fn draw_page(w: u32, h: u32, lk: &Look, title: &str, slots: &[Slot], footer: &str, now: i64, tz: Tz, lead: bool) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb(lk.white));
    let mut pen = Pen::new(&mut img);
    const M: i32 = 24;
    let (wi, hi) = (w as i32, h as i32);

    let mut top = 16;
    // when something was last delivered; the server's own tiles are simply today's
    let newest = slots.iter().filter_map(|s| s.tile).filter(|t| !t.built_in()).map(|t| t.changed).max();
    if !title.is_empty() || newest.is_some() {
        pen.text_fit(true, 38.0, M as f32, 50.0, (wi - 2 * M - 220) as f32, lk.black, title);
        if let Some(at) = newest {
            let when = day_time(at, tz);
            let tw = pen.width(false, 26.0, &when);
            pen.text(false, 26.0, (wi - M) as f32 - tw, 50.0, lk.black, &when);
        }
        pen.rect(M, 64, wi - 2 * M, 3, lk.black);
        top = 70;
    }
    let mut bottom = hi - 12;
    if !footer.is_empty() {
        let fw = pen.width(false, 20.0, footer);
        pen.text(false, 20.0, (wi - M) as f32 - fw, (hi - 12) as f32, lk.black, footer);
        bottom = hi - 36;
    }

    let lead = lead && slots.len() >= 2;
    let shown = &slots[..slots.len().min(if lead { MAX_LEAD } else { MAX_BOARD })];
    const GAP: i32 = 20;
    // each place: its rectangle, and whether a line separates it from the place above / left
    let mut places: Vec<Place> = vec![];
    if lead {
        // beside a lead a number, a status or a text gets what it needs, the lists share the rest
        let list = |s: &Slot| matches!(s.tile.map(|t| &t.body), Some(Body::List { .. }));
        let others = &shown[1..];
        let avail = bottom - top;
        let (x0, cw, mut y) = if w < h {
            let lead_h = avail * 2 / 5;
            places.push(((M, top, wi - 2 * M, lead_h), false, false));
            (M, wi - 2 * M, top + lead_h)
        } else {
            let cw = (wi - 2 * M - 2 * GAP) / 2;
            places.push(((M, top, cw, avail), false, false));
            (M + cw + 2 * GAP, cw, top)
        };
        let room = bottom - y;
        let lists = others.iter().filter(|s| list(s)).count() as i32;
        let n = others.len() as i32;
        let small = if lists == 0 { room / n } else { SMALL.min(room / n) };
        let long = if lists == 0 { small } else { (room - small * (n - lists)) / lists };
        for (r, s) in others.iter().enumerate() {
            let ch = if list(s) { long } else { small };
            places.push(((x0, y, cw, ch), r > 0 || w < h, w >= h));
            y += ch;
        }
    } else {
        // upright: one tile per row while they stay readable, then two columns
        let (cols, rows) = match (shown.len(), w < h) {
            (0, _) => return img,
            (1, _) => (1, 1),
            (n, true) if n <= 4 => (1, n as i32),
            (_, true) => (2, 3),
            (2, false) => (2, 1),
            (3 | 4, false) => (2, 2),
            (_, false) => (3, 2),
        };
        let cell_w = (wi - 2 * M - (cols - 1) * 2 * GAP) / cols;
        let cell_h = (bottom - top) / rows;
        for i in 0..shown.len() as i32 {
            let (col, row) = (i % cols, i / cols);
            places.push(((M + col * (cell_w + 2 * GAP), top + row * cell_h, cell_w, cell_h), row > 0, col > 0));
        }
    }
    for (slot, ((x, y, cw, ch), above, beside)) in shown.iter().zip(places) {
        if beside {
            pen.rect(x - GAP - 1, y + 14, 2, ch - 28, lk.black);
        }
        if above {
            pen.rect(x, y, cw, 2, lk.black);
        }
        draw_tile(&mut pen, lk, slot, (x, y, cw, ch), now, tz);
    }
    img
}

/// What `draw` makes at `w / scale` × `h / scale`, enlarged to `w` × `h` before it is
/// quantized: sizes here are pixels of the 7.3" panel, a sharper screen gets them larger (#49).
pub fn scaled(w: u32, h: u32, scale: u32, draw: impl FnOnce(u32, u32) -> RgbImage) -> RgbImage {
    if scale <= 1 {
        return draw(w, h);
    }
    image::imageops::resize(&draw(w / scale, h / scale), w, h, image::imageops::FilterType::Triangle)
}

/// Height of the strip `strip` lays over the bottom of a wide photo.
pub const STRIP_H: u32 = 92;
/// Under an upright photo every tile gets a line of its own, this high.
const STRIP_LINE: u32 = 50;

/// Up to three tiles on a white band at the bottom of `img`: label and what counts. Side by
/// side on a wide panel, one per line on an upright one. Returns the band's height.
pub fn strip(img: &mut RgbImage, lk: &Look, slots: &[Slot], now: i64) -> u32 {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let shown = &slots[..slots.len().min(MAX_STRIP)];
    if shown.is_empty() {
        return 0;
    }
    let lines = w < h;
    let band = if lines { 14 + STRIP_LINE * shown.len() as u32 } else { STRIP_H };
    let mut pen = Pen::new(img);
    let top = h - band as i32;
    pen.rect(0, top, w, band as i32, lk.white);
    pen.rect(0, top, w, 3, lk.black);
    const M: i32 = 20;
    let cell = (w - 2 * M) / shown.len() as i32;
    for (i, slot) in shown.iter().enumerate() {
        let x = M + i as i32 * cell;
        let room = (cell - 24) as f32;
        if i > 0 && !lines {
            pen.rect(x - 12, top + 16, 2, STRIP_H as i32 - 30, lk.black);
        }
        let (label, value, color) = match slot.tile {
            None => (slot.key.to_string(), "–".to_string(), lk.black),
            Some(t) => {
                let old = t.stale(now);
                // a sender's summary says it best; else what the tile holds, in one line
                let value = match &t.body {
                    _ if !t.summary.is_empty() => t.summary.clone(),
                    Body::Number { value, unit, .. } => with_unit(*value, unit),
                    Body::List { lines } => lines.iter().find(|l| !l.head() && !l.text().is_empty()).map(|l| l.text().to_string()).unwrap_or_else(|| "–".into()),
                    Body::Status { state: State::Ok, text } if text.is_empty() => "OK".into(),
                    Body::Status { text, .. } => text.clone(),
                    Body::Text { text } => text.clone(),
                };
                let color = match &t.body {
                    _ if old => lk.stale,
                    Body::Status { state: State::Problem, .. } | Body::Number { state: Some(State::Problem), .. } => lk.bad,
                    Body::Status { state: State::Ok, .. } | Body::Number { state: Some(State::Ok), .. } => lk.good,
                    Body::Status { state: State::Busy, .. } | Body::Number { state: Some(State::Busy), .. } => lk.busy,
                    _ => lk.black,
                };
                (t.label.clone(), value, color)
            }
        };
        if lines {
            // the value on the right as large as it fits, the label gets what is left
            let base = (top + 8 + (i as i32 + 1) * STRIP_LINE as i32 - 14) as f32;
            let full = (w - 2 * M) as f32;
            let size = if pen.width(true, 32.0, &value) <= full * 0.6 { 32.0 } else { 24.0 };
            let value = clip(&pen, true, size, &value, full * 0.6);
            let vw = pen.width(true, size, &value);
            pen.text(true, size, (w - M) as f32 - vw, base, color, &value);
            let label = clip(&pen, false, 22.0, &label, full - vw - 20.0);
            pen.text(false, 22.0, M as f32, base, lk.black, &label);
            continue;
        }
        let label = clip(&pen, false, 20.0, &label, room);
        pen.text(false, 20.0, x as f32, (top + 30) as f32, lk.black, &label);
        // what fits is shown large; longer texts smaller and cut
        if pen.width(true, 38.0, &value) <= room {
            pen.text(true, 38.0, x as f32, (top + 74) as f32, color, &value);
        } else {
            let value = clip(&pen, true, 24.0, &value, room);
            pen.text(true, 24.0, x as f32, (top + 68) as f32, color, &value);
        }
    }
    band
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::PURE;
    use crate::tiles::Body;

    const TZ: Tz = chrono_tz::Europe::Berlin;

    fn tile(key: &str, body: Body) -> Tile {
        let v = serde_json::json!({ "key": key, "label": format!("Label {key}"), "updated": 1_000, "changed": 1_000 });
        // built through the store's own type: fields this file does not see stay private there
        crate::tiles::test_tile(v, body)
    }

    fn pure(img: &RgbImage) -> bool {
        img.pixels().all(|p| PURE.contains(&p.0))
    }

    #[test]
    fn numbers_are_shown_plainly() {
        assert_eq!((number(1284.0).as_str(), number(7.26).as_str(), number(-3.0).as_str()), ("1 284", "7.3", "−3"));
        assert_eq!(with_unit(25.0, "h"), "25 h");
        let c = change(15.0, "", Good::Up, &[12.0, 15.0]).unwrap();
        assert_eq!((c.0, c.1.as_str(), c.2), (true, "3", Some(true)));
        let c = change(25.0, "h", Good::Down, &[20.0, 25.0]).unwrap();
        assert_eq!((c.1.as_str(), c.2), ("25.0 %", Some(false)));
        assert!(change(5.0, "", Good::None, &[5.0, 5.0]).is_none() && change(5.0, "", Good::None, &[5.0]).is_none());
    }

    #[test]
    fn every_kind_draws_in_pure_inks_at_every_grid() {
        let tiles = [
            tile("n", Body::Number { value: 23.0, unit: "h".into(), good: Good::Down, history: vec![30.0, 20.0, 23.0], state: None }),
            tile("l", Body::List { lines: (1..=8).map(|i| format!("Line number {i} that is rather long for a narrow tile").into()).collect() }),
            tile("s", Body::Status { state: State::Warning, text: "Build is slow since this morning, look at the queue".into() }),
            tile("t", Body::Text { text: "On call this week: Sam, then Alex from Thursday".into() }),
            tile("p", Body::Status { state: State::Problem, text: String::new() }),
        ];
        let mut slots: Vec<Slot> = tiles.iter().map(|t| Slot { key: &t.key, tile: Some(t) }).collect();
        slots.push(Slot { key: "not.there.yet", tile: None });
        for (w, h) in [(800, 480), (480, 800)] {
            for n in 0..=slots.len() {
                let img = draw(w, h, &crate::inks::SPECTRA6.look(), "Work", &slots[..n], "Battery 80 %", 2_000, TZ);
                assert!(pure(&img), "{n} tiles");
                let ink = img.pixels().filter(|p| p.0 != PURE[1]).count();
                assert!(ink > 1_000 && (n == 0 || ink > 4_000), "{n} tiles at {w}×{h}: {ink}");
            }
        }
        // the same tiles give the same picture, whenever it is drawn
        assert_eq!(draw(800, 480, &crate::inks::SPECTRA6.look(), "Work", &slots, "", 2_000, TZ).as_raw(), draw(800, 480, &crate::inks::SPECTRA6.look(), "Work", &slots, "", 9_000, TZ).as_raw());
    }

    /// A leading tile (#51) takes the left column at full height; alone it is no different.
    #[test]
    fn a_lead_tile_takes_a_column() {
        let lines: Vec<Line> = (1..=12).map(|i| format!("Session {i}").into()).collect();
        let list = tile("l", Body::List { lines });
        let n = tile("n", Body::Number { value: 3.0, unit: String::new(), good: Good::Down, history: vec![], state: Some(State::Problem) });
        let s = tile("s", Body::Status { state: State::Busy, text: String::new() });
        let slots = [Slot { key: "l", tile: Some(&list) }, Slot { key: "n", tile: Some(&n) }, Slot { key: "s", tile: Some(&s) }];
        let lk = crate::inks::SPECTRA6.look();
        for (w, h) in [(800, 480), (480, 800)] {
            let plain = draw(w, h, &lk, "", &slots, "", 2_000, TZ);
            let led = draw_page(w, h, &lk, "", &slots, "", 2_000, TZ, true);
            assert!(pure(&led) && plain.as_raw() != led.as_raw());
            assert_eq!(draw(w, h, &lk, "", &slots[..1], "", 2_000, TZ).as_raw(), draw_page(w, h, &lk, "", &slots[..1], "", 2_000, TZ, true).as_raw());
        }
        // on a wide panel the left column runs the whole height: more lines than in a 2×2 cell
        let rows = |img: &RgbImage| (0..480).filter(|y| (24..300).any(|x| img.get_pixel(x, *y).0 == PURE[0])).count();
        let plain = draw(800, 480, &lk, "", &slots, "", 2_000, TZ);
        let led = draw_page(800, 480, &lk, "", &slots, "", 2_000, TZ, true);
        assert!(rows(&led) > rows(&plain) + 30, "{} {}", rows(&led), rows(&plain));
        // a seventh tile never shows with a lead: five at most
        assert_eq!(MAX_LEAD, 5);
    }

    /// Deep rows keep room for their text (#51 review): where an indented row would squeeze its
    /// text, cell columns go first.
    #[test]
    fn indent_keeps_room_for_text() {
        use crate::tiles::{Cell, Row};
        let lk = crate::inks::SPECTRA6.look();
        let cells = |c: [State; 3]| c.iter().map(|s| Cell { state: Some(*s), value: "3/5".into() }).collect::<Vec<_>>();
        let marks = |indent: u8, w: i32| {
            let t = tile("x", Body::List { lines: vec![Line::Row(Row { text: "#42 coupons".into(), cells: cells([State::Problem, State::Ok, State::Busy]), indent, head: false })] });
            let mut img = RgbImage::from_pixel(800, 480, Rgb(lk.white));
            draw_tile(&mut Pen::new(&mut img), &lk, &Slot { key: "x", tile: Some(&t) }, (10, 10, w, 200), 2_000, TZ);
            [State::Problem, State::Ok, State::Busy].iter().filter(|s| img.pixels().any(|p| p.0 == style(&lk, **s).0)).count()
        };
        let mut differs = false;
        for w in (200..=400).step_by(8) {
            let (flat, deep) = (marks(0, w), marks(2, w));
            assert!(deep <= flat, "at {w}: {deep} > {flat}");
            differs |= deep < flat;
        }
        assert!(differs, "an indent never cost a column");
    }

    /// Five tiles with a lead under a title and above a footer: every tile stays inside its
    /// place, and a list shows at least one line, not only how many more there are.
    #[test]
    fn five_with_a_lead_stay_inside() {
        let lines: Vec<Line> = (1..=12).map(|i| format!("Session {i}").into()).collect();
        let list = tile("l", Body::List { lines: lines.clone() });
        let n = tile("n", Body::Number { value: 3.0, unit: String::new(), good: Good::Down, history: vec![1.0, 5.0, 3.0], state: Some(State::Problem) });
        let s = tile("s", Body::Status { state: State::Busy, text: "Deploy of the shop, step 3 of 5".into() });
        let t = tile("t", Body::Text { text: "Sam until Thursday".into() });
        let l2 = tile("m", Body::List { lines });
        let lk = crate::inks::SPECTRA6.look();
        for (w, h) in [(800, 480), (480, 800)] {
            for others in [[&n, &s, &t, &l2], [&l2, &l2, &l2, &l2], [&n, &s, &t, &n]] {
                let mut all = vec![Slot { key: "l", tile: Some(&list) }];
                all.extend(others.iter().map(|o| Slot { key: &o.key, tile: Some(*o) }));
                assert!(pure(&draw_page(w, h, &lk, "Desk", &all, "Battery 80 %", 2_000, TZ, true)));
            }
        }
        // inside: draw each kind into a short place and look for ink outside it
        for ch in [88, 93, 104, 120, 150] {
            for cw in [356, 432] {
                for t in [&n, &s, &t, &list] {
                    let mut img = RgbImage::from_pixel(800, 480, Rgb(lk.white));
                    let mut pen = Pen::new(&mut img);
                    draw_tile(&mut pen, &lk, &Slot { key: &t.key, tile: Some(t) }, (100, 100, cw, ch), 2_000, TZ);
                    let outside = img.enumerate_pixels().filter(|(x, y, p)| p.0 != lk.white && !((100..100 + cw as u32).contains(x) && (100..100 + ch as u32).contains(y))).count();
                    assert_eq!(outside, 0, "{} at {cw}×{ch}", t.key);
                    // a list shows a line of its own above any count
                    if t.key == "l" {
                        let inked = |y0: u32, y1: u32| (y0..y1).any(|y| (100..300).any(|x| img.get_pixel(x, y).0 == lk.black));
                        assert!(inked(100 + 36, 100 + ch as u32), "list at {cw}×{ch} shows no line");
                    }
                }
            }
        }
    }

    /// Lines with cells (#51): marks and values in columns, in pure inks at every grid; a plain
    /// line inside them draws as it always did.
    #[test]
    fn rows_with_cells_draw() {
        use crate::tiles::{Cell, Row};
        let row = |text: &str, cells: Vec<Cell>, indent: u8, head: bool| Line::Row(Row { text: text.into(), cells, indent, head });
        let c = |state: Option<State>, value: &str| Cell { state, value: value.into() };
        let lines = vec![
            row("rahmen", vec![], 0, true),
            row("structured-tiles", vec![c(Some(State::Busy), "3/5"), c(Some(State::Ok), ""), c(None, "7")], 0, false),
            row("kindle", vec![c(Some(State::Problem), "fail")], 1, false),
            Line::Plain("a plain line".into()),
        ];
        let t = tile("l", Body::List { lines });
        let slots: Vec<Slot> = (0..6).map(|_| Slot { key: "l", tile: Some(&t) }).collect();
        for (w, h) in [(800, 480), (480, 800)] {
            for n in 1..=6 {
                let img = draw(w, h, &crate::inks::SPECTRA6.look(), "", &slots[..n], "", 2_000, TZ);
                assert!(pure(&img), "{n} at {w}×{h}");
            }
        }
        // a heading is never left alone as the last line
        let heads: Vec<Line> = (0..20).map(|i| row(&format!("repo {i}"), vec![], 0, i % 2 == 0)).collect();
        let t = tile("h", Body::List { lines: heads });
        let img = draw(800, 480, &crate::inks::SPECTRA6.look(), "", &[Slot { key: "h", tile: Some(&t) }], "", 2_000, TZ);
        assert!(pure(&img));
    }

    #[test]
    fn strip_covers_only_the_bottom() {
        let t = tile("n", Body::Number { value: 7.0, unit: String::new(), good: Good::None, history: vec![7.0], state: None });
        let mut img = RgbImage::from_pixel(800, 480, Rgb([10, 200, 90]));
        let two = [Slot { key: "n", tile: Some(&t) }, Slot { key: "missing", tile: None }];
        assert_eq!(strip(&mut img, &crate::inks::SPECTRA6.look(), &two, 2_000), STRIP_H);
        assert_eq!(img.get_pixel(400, 480 - STRIP_H - 1).0, [10, 200, 90]);
        assert_eq!(img.get_pixel(5, 479).0, PURE[1]);
        // upright: a line per tile
        let mut img = RgbImage::from_pixel(480, 800, Rgb([10, 200, 90]));
        let band = strip(&mut img, &crate::inks::SPECTRA6.look(), &two, 2_000);
        assert_eq!(band, 14 + 2 * STRIP_LINE);
        assert_eq!(img.get_pixel(240, 800 - band - 1).0, [10, 200, 90]);
        assert_eq!(img.get_pixel(5, 799).0, PURE[1]);
        assert_eq!(strip(&mut img, &crate::inks::SPECTRA6.look(), &[], 2_000), 0);
    }
}

/// Example pictures to look at: `cargo test --release board_examples -- --ignored --nocapture`.
#[cfg(test)]
mod examples {
    use super::*;
    use crate::tiles::{test_tile, Body};
    use serde_json::json;

    #[test]
    #[ignore]
    fn board_examples() {
        let t = |key: &str, label: &str, body: Body| test_tile(json!({ "key": key, "label": label, "updated": 1_798_000_000, "changed": 1_798_000_000 }), body);
        let tiles = [
            t("a", "Merged this week", Body::Number { value: 23.0, unit: String::new(), good: Good::Up, history: vec![14.0, 18.0, 12.0, 20.0, 17.0, 19.0, 23.0], state: None }),
            t("b", "Time to merge", Body::Number { value: 26.0, unit: "h".into(), good: Good::Down, history: vec![31.0, 28.0, 35.0, 22.0, 20.0, 26.0], state: None }),
            t("c", "Build", Body::Status { state: State::Warning, text: "Queue is slow since this morning".into() }),
            t("d", "Waiting for review", Body::List { lines: vec!["Billing: retry on timeout".into(), "Search: new ranking flag".into(), "Docs: onboarding".into(), "Infra: bump runners".into()] }),
            t("e", "On call", Body::Text { text: "Sam until Thursday, then Alex".into() }),
            t("f", "Deploys", Body::Status { state: State::Ok, text: String::new() }),
        ];
        let slots: Vec<Slot> = tiles.iter().map(|t| Slot { key: &t.key, tile: Some(t) }).collect();
        let dir = std::env::temp_dir().join("rahmen-board");
        std::fs::create_dir_all(&dir).unwrap();
        for n in [1, 2, 4, 6] {
            draw(800, 480, &crate::inks::SPECTRA6.look(), "Work", &slots[..n], "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin).save(dir.join(format!("board-{n}.png"))).unwrap();
            draw(800, 480, &crate::inks::BW.look(), "Work", &slots[..n], "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin).save(dir.join(format!("bw-board-{n}.png"))).unwrap();
        }
        for n in 1..=6 {
            draw(480, 800, &crate::inks::SPECTRA6.look(), "Work", &slots[..n], "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin).save(dir.join(format!("upright-{n}.png"))).unwrap();
        }
        // structured tiles (#51): coding sessions and pull requests, as a sender like remora fills them
        {
            use crate::tiles::{Cell, Row};
            let row = |text: &str, cells: Vec<Cell>, indent: u8, head: bool| Line::Row(Row { text: text.into(), cells, indent, head });
            let c = |state: Option<State>, value: &str| Cell { state, value: value.into() };
            let sessions = test_tile(json!({ "key": "remora.sessions", "label": "Sessions", "updated": 1_798_000_000, "changed": 1_798_000_000 }), Body::List { lines: vec![
                row("rahmen", vec![], 0, true),
                row("structured-tiles", vec![c(Some(State::Problem), "4 min")], 0, false),
                row("kindle-docs", vec![c(Some(State::Warning), "12 min")], 0, false),
                row("tile-scale", vec![c(Some(State::Busy), "1 h")], 0, false),
                row("powered-panels", vec![c(None, "2 h")], 0, false),
                row("remora", vec![], 0, true),
                row("json-contract", vec![c(Some(State::Busy), "8 min")], 0, false),
                row("pr-fields", vec![c(None, "1 d")], 0, false),
                row("sender", vec![c(None, "2 d")], 0, false),
                row("old-branch", vec![c(None, "5 d")], 0, false),
            ] });
            let waits = test_tile(json!({ "key": "remora.waits", "label": "Waiting for you", "updated": 1_798_000_000, "changed": 1_798_000_000, "summary": "1 waiting" }), Body::Number { value: 1.0, unit: String::new(), good: Good::Down, history: vec![], state: Some(State::Problem) });
            let prs = test_tile(json!({ "key": "remora.prs", "label": "Pull requests", "updated": 1_798_000_000, "changed": 1_798_000_000 }), Body::List { lines: vec![
                row("#51 structured-tiles", vec![c(Some(State::Busy), "3/5"), c(None, "review"), c(None, "7")], 0, false),
                row("#53 tile-docs", vec![c(Some(State::Ok), "5/5"), c(Some(State::Ok), "ok"), c(None, "2")], 1, false),
                row("#52 powered", vec![c(Some(State::Problem), "1/5"), c(Some(State::Warning), "changes"), c(None, "12")], 0, false),
                row("#50 tile-scale", vec![c(Some(State::Ok), "merged")], 0, false),
            ] });
            let build = test_tile(json!({ "key": "remora.build", "label": "Build", "updated": 1_798_000_000, "changed": 1_798_000_000 }), Body::Status { state: State::Busy, text: "Deploy to staging".into() });
            let slots = [Slot { key: "remora.sessions", tile: Some(&sessions) }, Slot { key: "remora.waits", tile: Some(&waits) }, Slot { key: "remora.prs", tile: Some(&prs) }, Slot { key: "remora.build", tile: Some(&build) }];
            let tz = chrono_tz::Europe::Berlin;
            let s6 = crate::inks::SPECTRA6.look();
            draw(800, 480, &s6, "Desk", &slots, "", 1_798_000_100, tz).save(dir.join("remora-2x2.png")).unwrap();
            draw_page(800, 480, &s6, "Desk", &slots[..3], "", 1_798_000_100, tz, true).save(dir.join("remora-lead.png")).unwrap();
            draw_page(800, 480, &s6, "Desk", &slots, "", 1_798_000_100, tz, true).save(dir.join("remora-lead-4.png")).unwrap();
            // five, the most a lead takes, under a title and above a footer
            let five = [slots[0], slots[1], slots[2], slots[3], slots[1]];
            draw_page(800, 480, &s6, "Desk", &five, "Battery 80 %", 1_798_000_100, tz, true).save(dir.join("remora-lead-5.png")).unwrap();
            draw_page(480, 800, &s6, "Desk", &five, "Battery 80 %", 1_798_000_100, tz, true).save(dir.join("remora-upright-lead-5.png")).unwrap();
            draw_page(480, 800, &s6, "Desk", &slots[..3], "", 1_798_000_100, tz, true).save(dir.join("remora-upright-lead.png")).unwrap();
            draw(800, 480, &s6, "Desk", &[slots[0], slots[1], slots[2], slots[3], slots[0], slots[2]], "", 1_798_000_100, tz).save(dir.join("remora-3x2.png")).unwrap();
            draw_page(800, 480, &crate::inks::BW.look(), "Desk", &slots[..3], "", 1_798_000_100, tz, true).save(dir.join("remora-bw-lead.png")).unwrap();
            let mut photo = RgbImage::from_fn(800, 480, |x, y| Rgb([(x / 4) as u8, (y / 2) as u8, 140]));
            strip(&mut photo, &s6, &slots[1..], 1_798_000_100);
            photo.save(dir.join("remora-strip.png")).unwrap();
            let grey = &crate::inks::GREY16;
            let idx = grey.quantize(&scaled(1072, 1448, 2, |w, h| draw_page(w, h, &grey.look(), "Desk", &slots[..3], "", 1_798_000_100, tz, true)), grey.pure, false);
            RgbImage::from_fn(idx.width(), idx.height(), |x, y| Rgb(grey.pure[idx.get_pixel(x, y)[0] as usize])).save(dir.join("remora-kindle-hd-lead.png")).unwrap();
        }
        // the old sources' tiles (#68): a family board
        {
            let date = chrono::NaiveDate::from_ymd_opt(2027, 1, 12).unwrap();
            crate::i18n::set_household("de");
            let d = crate::info::placeholder(date, false, true);
            let h = crate::info::placeholder(date, true, true);
            let waste = vec![("Restmüll".to_string(), date + chrono::Duration::days(1)), ("Wertstoff".to_string(), date + chrono::Duration::days(6)), ("Papier".to_string(), date + chrono::Duration::days(9))];
            let kids: Vec<crate::sources::KidDay> = d.kids.iter().zip(&h.kids).map(|(k, hk)| crate::sources::KidDay { kid: crate::info::Kid { homework: hk.homework.clone(), ..k.clone() }, date, data: true }).collect();
            let fam = crate::tiles::of_the_sources(&d.weather.trips, &kids, &waste, date, 1_798_000_000, crate::i18n::Lang::De);
            let pick = |k: &str| fam.iter().find(|t| t.key == k).unwrap();
            let s6 = crate::inks::SPECTRA6.look();
            let tz = chrono_tz::Europe::Berlin;
            let keys = ["rahmen.timetable.mia", "rahmen.timetable.ben", "rahmen.homework", "rahmen.waste", "rahmen.trip", "rahmen.timetable.lea"];
            let slots: Vec<Slot> = keys.iter().map(|k| Slot { key: k, tile: Some(pick(k)) }).collect();
            draw(800, 480, &s6, "Familie", &slots, "", 1_798_000_100, tz).save(dir.join("family-6.png")).unwrap();
            draw_page(800, 480, &s6, "Familie", &slots[..3], "", 1_798_000_100, tz, true).save(dir.join("family-lead.png")).unwrap();
            let mut photo = RgbImage::from_fn(800, 480, |x, y| Rgb([(x / 4) as u8, (y / 2) as u8, 140]));
            strip(&mut photo, &s6, &[slots[3], slots[4], slots[0]], 1_798_000_100);
            photo.save(dir.join("family-strip.png")).unwrap();
            // the same pages on black and white (E1001), through its frame and back
            let bw = crate::panels::Hung::flat(&crate::panels::E1001);
            let shown = |img: &RgbImage| crate::render::simulate(&bw.unpack(&bw.pack(&crate::inks::BW.quantize(img, crate::inks::BW.pure, false))), crate::inks::BW.measured, 800);
            let lk = crate::inks::BW.look();
            shown(&draw(800, 480, &lk, "Familie", &slots, "Akku 80 %", 1_798_000_100, tz)).save(dir.join("bw-family-6.png")).unwrap();
            shown(&draw_page(800, 480, &lk, "Familie", &slots[..3], "", 1_798_000_100, tz, true)).save(dir.join("bw-family-lead.png")).unwrap();
            let mut photo = RgbImage::from_fn(800, 480, |x, y| Rgb([(x / 4) as u8, (y / 2) as u8, 140]));
            let band = strip(&mut photo, &lk, &[slots[3], slots[4], slots[0]], 1_798_000_100);
            let dithered = crate::inks::BW.quantize(&photo, crate::inks::BW.measured, true);
            let pure = crate::inks::BW.quantize(&photo, crate::inks::BW.pure, false);
            let idx = image::GrayImage::from_fn(800, 480, |x, y| if y < 480 - band { *dithered.get_pixel(x, y) } else { *pure.get_pixel(x, y) });
            crate::render::simulate(&bw.unpack(&bw.pack(&idx)), crate::inks::BW.measured, 800).save(dir.join("bw-family-strip.png")).unwrap();
        }
        // a Kindle Paperwhite (#49): as it was, at full density, and enlarged from half size
        let grey = &crate::inks::GREY16;
        let kindle = |w, h| draw(w, h, &grey.look(), "Work", &slots[..4], "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin);
        let shown = |img: &RgbImage| { let idx = grey.quantize(img, grey.pure, false); RgbImage::from_fn(idx.width(), idx.height(), |x, y| Rgb(grey.pure[idx.get_pixel(x, y)[0] as usize])) };
        shown(&kindle(1072, 1448)).save(dir.join("kindle-hd-unscaled.png")).unwrap();
        shown(&scaled(1072, 1448, 2, kindle)).save(dir.join("kindle-hd.png")).unwrap();
        let mut photo = RgbImage::from_fn(800, 480, |x, y| Rgb([(x / 4) as u8, (y / 2) as u8, 140]));
        strip(&mut photo, &crate::inks::SPECTRA6.look(), &slots[..3], 1_798_000_100);
        photo.save(dir.join("strip.png")).unwrap();
        let mut photo = RgbImage::from_fn(480, 800, |x, y| Rgb([(x / 2) as u8, (y / 4) as u8, 140]));
        strip(&mut photo, &crate::inks::SPECTRA6.look(), &slots[..3], 1_798_000_100);
        photo.save(dir.join("strip-upright.png")).unwrap();
        println!("{}", dir.display());
    }
}

/// Spectra 6 pictures stay byte for byte what they were before ink sets (#31).
#[cfg(test)]
mod same_as_before {
    use super::*;
    use crate::tiles::{test_tile, Body};
    use serde_json::json;
    use sha2::Digest;

    fn board(w: u32, h: u32, slots: &[Slot], now: i64) -> RgbImage {
        draw(w, h, &crate::inks::SPECTRA6.look(), "Work", slots, "Battery 80 %", now, chrono_tz::Europe::Berlin)
    }
    fn strip_on(img: &mut RgbImage, slots: &[Slot], now: i64) -> u32 {
        strip(img, &crate::inks::SPECTRA6.look(), slots, now)
    }
    fn pack(idx: &image::GrayImage) -> Vec<u8> {
        crate::panels::E1002.pack(idx)
    }

    #[test]
    fn spectra_digest() {
        let t = |key: &str, body: Body| test_tile(json!({ "key": key, "label": format!("Label {key}"), "updated": 1_798_000_000, "changed": 1_798_000_000 }), body);
        let tiles = [
            t("a", Body::Number { value: 23.0, unit: String::new(), good: Good::Up, history: vec![14.0, 18.0, 12.0, 20.0, 17.0, 19.0, 23.0], state: None }),
            t("b", Body::Number { value: 26.0, unit: "h".into(), good: Good::Down, history: vec![31.0, 28.0, 35.0, 22.0, 20.0, 26.0], state: None }),
            t("c", Body::Status { state: State::Warning, text: "Queue is slow".into() }),
            t("d", Body::List { lines: (1..=6).map(|i| format!("Line {i}").into()).collect() }),
            t("e", Body::Status { state: State::Problem, text: String::new() }),
            t("f", Body::Status { state: State::Ok, text: String::new() }),
        ];
        let slots: Vec<Slot> = tiles.iter().map(|t| Slot { key: &t.key, tile: Some(t) }).collect();
        let mut h = sha2::Sha256::new();
        for now in [1_798_000_100, 1_799_000_000] {
            for (w, ht) in [(800, 480), (480, 800)] {
                let img = board(w, ht, &slots, now);
                let idx = crate::render::quantize(&img, &crate::settings::PURE, false);
                if (w, ht) == (800, 480) {
                    h.update(pack(&idx));
                }
                h.update(idx.as_raw());
                let mut photo = RgbImage::from_fn(w, ht, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8]));
                strip_on(&mut photo, &slots[..3], now);
                h.update(photo.as_raw());
            }
        }
        let grad = RgbImage::from_fn(300, 200, |x, y| Rgb([(x % 256) as u8, (y * 255 / 200) as u8, 128]));
        let q = crate::render::quantize(&grad, &crate::settings::MEASURED, true);
        h.update(q.as_raw());
        h.update(crate::render::simulate(&q, &crate::settings::MEASURED, 150).as_raw());
        let d: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        println!("DIGEST {d}");
        assert_eq!(d, "0278ca01eda5557a5996febe6b3704c27f8f337349f01c05062c345f2c7931dd");
    }
}

#[cfg(test)]
mod black_and_white {
    use super::*;
    use crate::inks::BW;
    use crate::tiles::{test_tile, Body};
    use serde_json::json;

    #[test]
    fn states_stay_apart_in_two_inks() {
        let t = |key: &str, state: State| test_tile(json!({ "key": key, "label": "Build", "updated": 1_000, "changed": 1_000 }), Body::Status { state, text: String::new() });
        let pic = |state: State| {
            let tile = t("s", state);
            let img = draw(800, 480, &BW.look(), "", &[Slot { key: "s", tile: Some(&tile) }], "", 2_000, chrono_tz::Europe::Berlin);
            assert!(img.pixels().all(|p| BW.pure.contains(&p.0)), "{state:?} draws only black and white");
            img.pixels().filter(|p| p.0 == BW.pure[0]).count()
        };
        let (ok, warn, bad) = (pic(State::Ok), pic(State::Warning), pic(State::Problem));
        // empty box < hatched box < full box, beside words of different length
        assert!(ok < warn && warn < bad, "{ok} {warn} {bad}");
        let busy = pic(State::Busy);
        assert!(![ok, warn, bad].contains(&busy), "{busy}");
    }

    /// A page made for the E1002 loses nothing on the E1001: whatever is drawn in any colour there
    /// is drawn in black here, but for the inside of the state boxes, whose fill says the state.
    #[test]
    fn a_colour_page_is_all_there_in_black() {
        let tile = |key: &str, body: Body| test_tile(json!({ "key": key, "label": format!("Label {key}"), "updated": 1_798_000_000, "changed": 1_798_000_000 }), body);
        let number = |good, history: Vec<f64>| Body::Number { value: *history.last().unwrap(), unit: String::new(), good, history, state: None };
        let plain = [
            tile("up", number(Good::Up, vec![12.0, 20.0, 23.0])),
            tile("down", number(Good::Up, vec![23.0, 20.0, 12.0])),
            tile("list", Body::List { lines: (1..=20).map(|i| format!("Line {i}").into()).collect() }),
            tile("text", Body::Text { text: "Sam until Thursday, then Alex".into() }),
        ];
        let states = [State::Ok, State::Warning, State::Problem, State::Busy].map(|s| tile("s", Body::Status { state: s, text: "since this morning".into() }));
        let ink = |w, h, lk: &Look, slots: &[Slot], now| -> Vec<bool> { draw(w, h, lk, "Page", slots, "Battery 80 %", now, chrono_tz::Europe::Berlin).pixels().map(|p| p.0 != lk.white).collect() };
        // up to date, and so old that every tile says from when it is
        for now in [1_798_000_100, 1_799_900_000] {
            for (w, h) in [(800, 480), (480, 800)] {
                let slots: Vec<Slot> = plain.iter().map(|t| Slot { key: &t.key, tile: Some(t) }).collect();
                assert_eq!(ink(w, h, &crate::inks::SPECTRA6.look(), &slots, now), ink(w, h, &BW.look(), &slots, now), "{w}×{h}");
                let slots: Vec<Slot> = states.iter().map(|t| Slot { key: &t.key, tile: Some(t) }).collect();
                let (colour, black) = (ink(w, h, &crate::inks::SPECTRA6.look(), &slots, now), ink(w, h, &BW.look(), &slots, now));
                assert!(black.iter().zip(&colour).all(|(b, c)| !b || *c), "nothing drawn only here");
                // four boxes at most lose their inside
                let lost = colour.iter().zip(&black).filter(|(c, b)| **c && !**b).count();
                assert!(lost > 0 && lost < 4 * 40 * 40, "{lost}");
            }
        }
    }

    /// Busy is a half-filled box, apart from hatched at a glance (#51): at the sizes a mark has on
    /// the E1002, in a status, in a 2×2 list and in a 3×2 list. Hatched is spread evenly over the
    /// box, half is all on the left.
    #[test]
    fn busy_is_not_hatched() {
        let lk = BW.look();
        for s in [36, 18, 16] {
            let share = |state: State| {
                let mut img = RgbImage::from_pixel(60, 60, Rgb(lk.white));
                framed(&mut Pen::new(&mut img), &lk, (10, 10, s), state);
                let inner = |x0: i32, x1: i32| {
                    let (mut ink, mut all) = (0, 0);
                    for y in 13..10 + s - 3 {
                        for x in x0..x1 {
                            all += 1;
                            ink += (img.get_pixel(x as u32, y as u32).0 == lk.black) as i32;
                        }
                    }
                    ink as f32 / all as f32
                };
                let half = (s - 6) / 2;
                (inner(13, 13 + half), inner(13 + half, 10 + s - 3))
            };
            let (bl, br) = share(State::Busy);
            let (hl, hr) = share(State::Warning);
            assert!(bl > 0.95 && br < 0.05, "busy at {s}: {bl} {br}");
            assert!((hl - hr).abs() < 0.2 && hl > 0.2 && hl < 0.5, "hatched at {s}: {hl} {hr}");
        }
    }
}
