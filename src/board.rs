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
use crate::tiles::{Body, Good, State, Tile};

/// Bump when drawing changes, so cached pictures are made again.
pub const VERSION: u32 = 1;
/// Tiles a board shows at most, and a strip under a photo.
pub const MAX_BOARD: usize = 6;
pub const MAX_STRIP: usize = 3;

/// One place on a page: the tile, or only its key while nobody has filled it yet.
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
    if w < 300 {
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

/// One tile in the rectangle `(x, y, w, h)`.
fn draw_tile(pen: &mut Pen, lk: &Look, slot: &Slot, (x, y, w, h): (i32, i32, i32, i32), now: i64, tz: Tz) {
    let f = fit(w, h);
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
        Body::Number { value, unit, good, history } => {
            let bars_w = if history.len() >= 2 { (w as f32 * 0.36) as i32 } else { 0 };
            let value_y = label_y + f.big * 0.98;
            pen.text_fit(true, f.big, left, value_y, (w - bars_w - 14) as f32, lk.black, &with_unit(*value, unit));
            if stale.is_none() {
                if let Some((up, text, news)) = change(*value, unit, *good, history) {
                    let color = match news {
                        Some(true) => lk.good,
                        Some(false) => lk.bad,
                        None => lk.black,
                    };
                    let a = (f.body * 0.85) as i32;
                    let cy = (value_y + f.body + 14.0).min(foot_y);
                    arrow(pen, x, cy as i32 - a + 2, a, up, color);
                    pen.text(true, f.body, left + a as f32 + 8.0, cy, color, &text);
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
            let more = lines.len().saturating_sub(lines_fit);
            for (i, line) in lines.iter().take(lines_fit).enumerate() {
                let ly = body_top + f.body + i as f32 * line_h;
                if more > 0 && i + 1 == lines_fit {
                    let rest = more + 1;
                    let text = match i18n::household() {
                        Lang::De => format!("+ {rest} weitere"),
                        Lang::En => format!("+ {rest} more"),
                    };
                    pen.text(false, f.body, left, ly, lk.accent, &text);
                } else {
                    let text = clip(pen, false, f.body, line, w as f32);
                    pen.text(false, f.body, left, ly, lk.black, &text);
                }
            }
        }
        Body::Status { state, text } => {
            let (color, fill, word) = match (state, i18n::household()) {
                (State::Ok, _) => (lk.good, lk.good_fill, "OK"),
                (State::Warning, Lang::De) => (lk.warn, lk.warn_fill, "Warnung"),
                (State::Warning, Lang::En) => (lk.warn, lk.warn_fill, "Warning"),
                (State::Problem, _) => (lk.bad, lk.bad_fill, "Problem"),
            };
            let size = f.big * 0.55;
            let sy = label_y + size + 12.0;
            let box_s = (size * 0.78) as i32;
            // yellow is faint on white: every state gets a black frame
            pen.rect(x, sy as i32 - box_s, box_s, box_s, lk.black);
            mark(pen, lk, (x + 3, sy as i32 - box_s + 3, box_s - 6), color, fill);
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

    let shown = &slots[..slots.len().min(MAX_BOARD)];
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
    const GAP: i32 = 20;
    let cell_w = (wi - 2 * M - (cols - 1) * 2 * GAP) / cols;
    let cell_h = (bottom - top) / rows;
    for (i, slot) in shown.iter().enumerate() {
        let (col, row) = (i as i32 % cols, i as i32 / cols);
        let x = M + col * (cell_w + 2 * GAP);
        let y = top + row * cell_h;
        if col > 0 {
            pen.rect(x - GAP - 1, y + 14, 2, cell_h - 28, lk.black);
        }
        if row > 0 {
            pen.rect(x, y, cell_w, 2, lk.black);
        }
        draw_tile(&mut pen, lk, slot, (x, y, cell_w, cell_h), now, tz);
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
                let value = match &t.body {
                    Body::Number { value, unit, .. } => with_unit(*value, unit),
                    Body::List { lines } => lines.first().cloned().unwrap_or_else(|| "–".into()),
                    Body::Status { state: State::Ok, text } if text.is_empty() => "OK".into(),
                    Body::Status { text, .. } => text.clone(),
                    Body::Text { text } => text.clone(),
                };
                let color = match &t.body {
                    _ if old => lk.stale,
                    Body::Status { state: State::Problem, .. } => lk.bad,
                    Body::Status { state: State::Ok, .. } => lk.good,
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
            tile("n", Body::Number { value: 23.0, unit: "h".into(), good: Good::Down, history: vec![30.0, 20.0, 23.0] }),
            tile("l", Body::List { lines: (1..=8).map(|i| format!("Line number {i} that is rather long for a narrow tile")).collect() }),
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

    #[test]
    fn strip_covers_only_the_bottom() {
        let t = tile("n", Body::Number { value: 7.0, unit: String::new(), good: Good::None, history: vec![7.0] });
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
            t("a", "Merged this week", Body::Number { value: 23.0, unit: String::new(), good: Good::Up, history: vec![14.0, 18.0, 12.0, 20.0, 17.0, 19.0, 23.0] }),
            t("b", "Time to merge", Body::Number { value: 26.0, unit: "h".into(), good: Good::Down, history: vec![31.0, 28.0, 35.0, 22.0, 20.0, 26.0] }),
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
            t("a", Body::Number { value: 23.0, unit: String::new(), good: Good::Up, history: vec![14.0, 18.0, 12.0, 20.0, 17.0, 19.0, 23.0] }),
            t("b", Body::Number { value: 26.0, unit: "h".into(), good: Good::Down, history: vec![31.0, 28.0, 35.0, 22.0, 20.0, 26.0] }),
            t("c", Body::Status { state: State::Warning, text: "Queue is slow".into() }),
            t("d", Body::List { lines: (1..=6).map(|i| format!("Line {i}")).collect() }),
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
    }
}
