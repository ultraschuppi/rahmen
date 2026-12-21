//! Cutout sugg    let faces = det.detect(&data);stions: for every photo and every target format (whole panel, half, third,
//! square) the crop that keeps the most of what matters, found deterministically:
//! edge detail on a slightly blurred copy, saturation, skin tone, and frontal faces
//! (SeetaFace via rustface, pure Rust, the model is compiled in). Nothing leaves the Pi.
//!
//! Windows of every position (8 px steps) and size (100 % down to 50 %) are scored the
//! smartcrop way: content inside counts with a centre/thirds bonus and an edge penalty,
//! content left outside counts against, a face cut through costs extra. Per format the
//! three best, barely overlapping windows are kept; "suitable" says whether the best one
//! still holds most of the picture's interest (a narrow strip from a wide photo often does not).

use anyhow::Result;
use image::imageops::{self, FilterType};
use image::RgbImage;
use rusqlite::params;
use serde::Serialize;

use crate::db::{now, Crop, Db};
use crate::library::Paths;
use crate::render;

const ANALYSE: u32 = 320;
const MODEL: &[u8] = include_bytes!("../model/seeta_fd_frontal_v1.0.bin");

/// The formats a cutout can have: key, width/height (the name comes from `label`).
pub struct Format {
    pub key: &'static str,
    pub ratio: f32,
}
/// Whole panel both ways round, and the 4:3 photo beside the information column.
pub const FORMATS: [Format; 3] = [
    Format { key: "full_landscape", ratio: 16.0 / 9.0 },
    Format { key: "full_portrait", ratio: 9.0 / 16.0 },
    Format { key: "wide", ratio: 4.0 / 3.0 },
];

impl Format {
    /// The name the web app shows, in the request's language.
    pub fn label(&self) -> String {
        match self.key {
            "full_landscape" => tr!("Whole panel, landscape", "Ganzes Panel, quer"),
            "full_portrait" => tr!("Whole panel, portrait", "Ganzes Panel, hochkant"),
            _ => tr!("Beside the info column", "Neben der Info-Spalte"),
        }
    }
}

pub fn format(key: &str) -> Option<&'static Format> {
    FORMATS.iter().find(|f| f.key == key)
}

#[derive(Clone, Debug, Serialize)]
pub struct Cutout {
    pub id: i64,
    pub photo_id: i64,
    pub format: String,
    pub crop: Crop,
    pub score: f32,
    pub suitable: bool,
    pub source: String,
    pub chosen: bool,
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

struct Maps {
    w: u32,
    h: u32,
    detail: Vec<f32>,
    sat: Vec<f32>,
    skin: Vec<f32>,
    face: Vec<f32>,
    faces: Vec<Rect>,
    /// sum of the per-pixel interest over the whole picture (for "suitable")
    total: f32,
}

fn analyse(img: &RgbImage) -> Maps {
    let (w, h) = (img.width(), img.height());
    // edges on a blurred copy: fine texture (plaster, fabric) averages away, object edges stay
    let soft = imageops::blur(img, 1.6);
    let luma: Vec<f32> = soft.pixels().map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
    let at = |x: i64, y: i64| luma[(y.clamp(0, h as i64 - 1) as u32 * w + x.clamp(0, w as i64 - 1) as u32) as usize];
    let n = (w * h) as usize;
    let (mut detail, mut sat, mut skin) = (vec![0.0; n], vec![0.0; n], vec![0.0; n]);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let i = (y as u32 * w + x as u32) as usize;
            let l = at(x, y);
            detail[i] = ((4.0 * l - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1)).abs() / 255.0).min(1.0);
            let p = img.get_pixel(x as u32, y as u32);
            let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
            let mx = r.max(g).max(b);
            let mn = r.min(g).min(b);
            let light = (mx + mn) / 2.0;
            let s = if mx == mn { 0.0 } else if light > 0.5 { (mx - mn) / (2.0 - mx - mn) } else { (mx - mn) / (mx + mn) };
            sat[i] = if light > 0.05 && light < 0.9 && s > 0.4 { (s - 0.4) / 0.6 } else { 0.0 };
            let mag = (r * r + g * g + b * b).sqrt();
            let cos = if mag > 0.0 { (r * 0.78 + g * 0.57 + b * 0.44) / mag / 1.0505 } else { 0.0 };
            let sk = (cos - 0.8) / 0.2;
            skin[i] = if light > 0.2 && light < 0.95 && sk > 0.0 { sk.min(1.0) } else { 0.0 };
        }
    }
    Maps { w, h, detail, sat, skin, face: vec![0.0; n], faces: vec![], total: 0.0 }
}

/// A fresh detector per photo: the detector is not Send, and parsing the model takes a moment only.
fn detector() -> Option<Box<dyn rustface::Detector>> {
    let model = rustface::read_model(std::io::Cursor::new(MODEL)).ok()?;
    let mut d = rustface::create_detector_with_model(model);
    d.set_min_face_size(20);
    d.set_score_thresh(2.0);
    d.set_pyramid_scale_factor(0.8);
    d.set_slide_window_step(4, 4);
    Some(d)
}

/// Frontal faces, detected on a 640 px copy, stored as slightly enlarged boxes in analysis coordinates.
fn detect_faces(img: &RgbImage, m: &mut Maps) {
    let Some(mut det) = detector() else { return };
    let (w, h) = (img.width(), img.height());
    let f = 640.0 / w.max(h) as f32;
    let (dw, dh) = (((w as f32 * f) as u32).max(1), ((h as f32 * f) as u32).max(1));
    let gray = imageops::grayscale(&imageops::resize(img, dw, dh, FilterType::Triangle));
    let data = rustface::ImageData::new(gray.as_raw(), dw, dh);
    let faces = det.detect(&data);
    let k = m.w as f32 / dw as f32;
    for face in faces {
        let b = face.bbox();
        let (bw, bh) = (b.width() as f32 * 1.25, b.height() as f32 * 1.25);
        let bx = (b.x() as f32 - (bw - b.width() as f32) / 2.0).max(0.0);
        let by = (b.y() as f32 - (bh - b.height() as f32) / 2.0).max(0.0);
        let r = Rect { x: (bx * k) as u32, y: (by * k) as u32, w: ((bw * k) as u32).min(m.w), h: ((bh * k) as u32).min(m.h) };
        for y in r.y..(r.y + r.h).min(m.h) {
            for x in r.x..(r.x + r.w).min(m.w) {
                m.face[(y * m.w + x) as usize] = 1.0;
            }
        }
        m.faces.push(r);
    }
}

fn interest(m: &Maps, i: usize) -> f32 {
    let d = m.detail[i];
    d * 0.2 + m.skin[i] * (d + 0.01) * 1.8 + m.sat[i] * (d + 0.2) * 0.1 + m.face[i] * 0.8
}

fn thirds(x: f32) -> f32 {
    let x = ((x - 1.0 / 3.0 + 1.0) % 2.0 * 0.5 - 0.5) * 16.0;
    (1.0 - x * x).max(0.0)
}

/// smartcrop importance of a pixel for a window: inside a centre/thirds bonus and an edge
/// penalty, outside a flat penalty.
fn importance(c: &Rect, x: u32, y: u32) -> f32 {
    if x < c.x || x >= c.x + c.w || y < c.y || y >= c.y + c.h {
        return -0.5;
    }
    let px = (0.5 - (x - c.x) as f32 / c.w as f32).abs() * 2.0;
    let py = (0.5 - (y - c.y) as f32 / c.h as f32).abs() * 2.0;
    let dx = (px - 0.6).max(0.0);
    let dy = (py - 0.6).max(0.0);
    let d = (dx * dx + dy * dy) * -20.0;
    let mut s = 1.41 - (px * px + py * py).sqrt();
    s += (s + d + 0.5).max(0.0) * 1.2 * (thirds(px) + thirds(py));
    s + d
}

fn inside_frac(a: &Rect, c: &Rect) -> f32 {
    let x0 = a.x.max(c.x) as f32;
    let y0 = a.y.max(c.y) as f32;
    let x1 = (a.x + a.w).min(c.x + c.w) as f32;
    let y1 = (a.y + a.h).min(c.y + c.h) as f32;
    ((x1 - x0).max(0.0) * (y1 - y0).max(0.0)) / (a.w * a.h).max(1) as f32
}

/// (score per pixel, share of the picture's interest inside the window)
fn score(m: &Maps, c: &Rect) -> (f32, f32) {
    let (mut total, mut inside) = (0.0f32, 0.0f32);
    let mut y = 0;
    while y < m.h {
        let mut x = 0;
        while x < m.w {
            let i = (y * m.w + x) as usize;
            let v = interest(m, i);
            let imp = importance(c, x, y);
            total += v * imp;
            if imp > -0.5 {
                inside += v;
            }
            x += 2;
        }
        y += 2;
    }
    let mut s = total / (c.w * c.h) as f32;
    for f in &m.faces {
        let frac = inside_frac(f, c);
        if frac > 0.05 && frac < 0.9 {
            s -= 0.05 * (1.0 - frac);
        }
    }
    (s, if m.total > 0.0 { inside / m.total } else { 1.0 })
}

fn iou(a: &Rect, b: &Rect) -> f32 {
    let x0 = a.x.max(b.x) as f32;
    let y0 = a.y.max(b.y) as f32;
    let x1 = (a.x + a.w).min(b.x + b.w) as f32;
    let y1 = (a.y + a.h).min(b.y + b.h) as f32;
    let inter = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
    inter / ((a.w * a.h + b.w * b.h) as f32 - inter)
}

struct Cand {
    rect: Rect,
    score: f32,
    coverage: f32,
}

/// The three best windows of this aspect, best first.
fn candidates(m: &Maps, ratio: f32) -> Vec<Cand> {
    let (maxw, maxh) = if (m.w as f32 / m.h as f32) > ratio { ((m.h as f32 * ratio) as u32, m.h) } else { (m.w, (m.w as f32 / ratio) as u32) };
    let mut all = vec![];
    let mut scale = 1.0f32;
    while scale >= 0.5 {
        let w = ((maxw as f32 * scale) as u32).max(8).min(m.w);
        let h = ((maxh as f32 * scale) as u32).max(8).min(m.h);
        let mut y = 0;
        while y + h <= m.h {
            let mut x = 0;
            while x + w <= m.w {
                let r = Rect { x, y, w, h };
                let (s, cov) = score(m, &r);
                // bigger windows are preferred: a smaller one has to win clearly
                all.push(Cand { rect: r, score: s * (0.45 + 0.55 * scale), coverage: cov });
                x += 8;
            }
            y += 8;
        }
        scale -= 0.1;
    }
    all.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut picked: Vec<Cand> = vec![];
    for c in all {
        if picked.iter().all(|p| iou(&p.rect, &c.rect) < 0.5) {
            picked.push(c);
            if picked.len() == 3 {
                break;
            }
        }
    }
    picked
}

/// Does this window hold enough of the picture? Faces must not be cut, and either a face is
/// in or most of the interest is.
fn suitable(m: &Maps, c: &Cand) -> bool {
    let face_in = m.faces.iter().any(|f| inside_frac(f, &c.rect) >= 0.9);
    let face_cut = m.faces.iter().any(|f| {
        let fr = inside_frac(f, &c.rect);
        fr > 0.1 && fr < 0.9
    });
    if face_cut {
        return false;
    }
    if !m.faces.is_empty() && !face_in {
        return false;
    }
    c.coverage >= 0.35 || (face_in && c.coverage >= 0.2)
}

/// Computes suggestions for one photo and stores them, replacing earlier automatic ones that
/// were not chosen. Blocking (about half a second per photo on a PC, a few on a Pi).
pub fn suggest(db: &Db, paths: &Paths, photo_id: i64) -> Result<Vec<Cutout>> {
    let p = db.photo(photo_id).ok_or_else(|| anyhow::anyhow!("photo {photo_id} not found"))?;
    let img = render::open_photo(&paths.original(&p))?;
    let (w, h) = (img.width(), img.height());
    let f = ANALYSE as f32 / w.max(h) as f32;
    let small = imageops::resize(&img, ((w as f32 * f) as u32).max(1), ((h as f32 * f) as u32).max(1), FilterType::Triangle);
    let mut m = analyse(&small);
    detect_faces(&small, &mut m);
    m.total = (0..(m.w * m.h) as usize).step_by(2).map(|i| interest(&m, i)).sum::<f32>();
    let t = now();
    {
        let c = db.conn();
        c.execute("DELETE FROM cutouts WHERE photo_id=? AND source='auto' AND chosen=0", [photo_id])?;
        for fmt in FORMATS.iter() {
            for cand in candidates(&m, fmt.ratio) {
                let crop = Crop {
                    x: cand.rect.x as f32 / m.w as f32,
                    y: cand.rect.y as f32 / m.h as f32,
                    w: cand.rect.w as f32 / m.w as f32,
                    h: cand.rect.h as f32 / m.h as f32,
                };
                c.execute(
                    "INSERT INTO cutouts(photo_id, format, x, y, w, h, score, suitable, source, chosen, created_at) \
                     VALUES(?,?,?,?,?,?,?,?,'auto',0,?)",
                    params![photo_id, fmt.key, crop.x, crop.y, crop.w, crop.h, cand.score, suitable(&m, &cand) as i64, t],
                )?;
            }
        }
    }
    Ok(db.cutouts(photo_id))
}
