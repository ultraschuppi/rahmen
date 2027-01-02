//! Straightening a photo taken with a tilted camera. The angle belongs to the photo (`photos.tilt`,
//! degrees, clockwise as seen); the original file stays as it was. A turned photo is cut to the
//! largest upright rectangle of its own shape that the turned picture fills, so its width to
//! height stays and crops (shares of it) keep working. The turned copy lies beside the thumbnails
//! and is made when first asked for (`Paths::picture`).

use anyhow::Result;
use image::{Rgb, RgbImage};

use crate::db::{Crop, Db, Photo};
use crate::library::Paths;
use crate::render;

/// The most a photo is turned, in degrees.
pub const MAX: f32 = 10.0;
/// The turned copy's longer side: twice the panel's.
const SIDE: f32 = 5120.0;

/// How much of each side is left when w × h is turned.
fn left(w: f32, h: f32, tilt: f32) -> f32 {
    let (s, c) = tilt.abs().to_radians().sin_cos();
    (w / (w * c + h * s)).min(h / (w * s + h * c))
}

pub fn turn(img: &RgbImage, tilt: f32) -> RgbImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let part = left(w, h, tilt);
    let out = (SIDE / (w.max(h) * part)).min(1.0);
    let (tw, th) = (((w * part * out) as u32).max(1), ((h * part * out) as u32).max(1));
    let (s, c) = tilt.to_radians().sin_cos();
    RgbImage::from_fn(tw, th, |x, y| {
        let (dx, dy) = ((x as f32 + 0.5 - tw as f32 / 2.0) / out, (y as f32 + 0.5 - th as f32 / 2.0) / out);
        let sx = (w / 2.0 + c * dx + s * dy - 0.5).clamp(0.0, w - 1.0);
        let sy = (h / 2.0 - s * dx + c * dy - 0.5).clamp(0.0, h - 1.0);
        let (x0, y0) = (sx as u32, sy as u32);
        let (x1, y1) = ((x0 + 1).min(img.width() - 1), (y0 + 1).min(img.height() - 1));
        let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
        let (a, b, d, e) = (img.get_pixel(x0, y0), img.get_pixel(x1, y0), img.get_pixel(x0, y1), img.get_pixel(x1, y1));
        Rgb(std::array::from_fn(|i| {
            let top = a[i] as f32 * (1.0 - fx) + b[i] as f32 * fx;
            let low = d[i] as f32 * (1.0 - fx) + e[i] as f32 * fx;
            (top * (1.0 - fy) + low * fy).round() as u8
        }))
    })
}

/// A crop of a w × h photo turned by `from`, as the crop that shows the same when turned by `to`.
pub fn moved(c: Crop, w: f32, h: f32, from: f32, to: f32) -> Crop {
    let (a, b) = (left(w, h, from), left(w, h, to));
    let (dx, dy) = ((c.x + c.w / 2.0 - 0.5) * w * a, (c.y + c.h / 2.0 - 0.5) * h * a);
    let (s, co) = (to - from).to_radians().sin_cos();
    let (nx, ny) = (co * dx - s * dy, s * dx + co * dy);
    // both sides by the same factor: the crop keeps its shape
    let k = (a / b).min(1.0 / c.w).min(1.0 / c.h);
    let (cw, ch) = (c.w * k, c.h * k);
    Crop { x: (nx / (w * b) + 0.5 - cw / 2.0).clamp(0.0, 1.0 - cw), y: (ny / (h * b) + 0.5 - ch / 2.0).clamp(0.0, 1.0 - ch), w: cw, h: ch }
}

/// Stores a photo's angle, moves its crops and cutouts along and drops the copies of the old one.
pub fn set(db: &Db, paths: &Paths, p: &Photo, tilt: f32) -> Result<()> {
    let (w, h) = (p.width as f32, p.height as f32);
    let to = |c: Crop| moved(c, w, h, p.tilt, tilt);
    let cutouts = db.cutouts(p.id);
    {
        let mut c = db.conn();
        let tx = c.transaction()?;
        let crop = |c: Option<Crop>| c.map(|c| serde_json::to_string(&to(c))).transpose();
        tx.execute(
            "UPDATE photos SET tilt=?, crop_portrait=?, crop_landscape=?, rev=rev+1 WHERE id=?",
            rusqlite::params![tilt, crop(p.crop_portrait)?, crop(p.crop_landscape)?, p.id],
        )?;
        for cut in cutouts {
            let n = to(cut.crop);
            tx.execute("UPDATE cutouts SET x=?, y=?, w=?, h=? WHERE id=?", rusqlite::params![n.x, n.y, n.w, n.h, cut.id])?;
        }
        tx.commit()?;
    }
    forget(paths, p.id);
    Ok(())
}

/// Removes every copy made from the photo; they are made again when asked for.
pub fn forget(paths: &Paths, id: i64) {
    let _ = std::fs::remove_file(paths.thumb(id));
    let copies = format!("{id}.");
    for f in std::fs::read_dir(&paths.thumbs).into_iter().flatten().flatten() {
        if f.file_name().to_str().is_some_and(|n| n.starts_with(&copies)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The angle that would level the longest nearly horizontal line of the picture, if one runs across
/// most of it (a horizon at sea, a shore): None when there is none or it is level already.
/// Only ever a suggestion: a slope or a table edge looks the same.
pub fn suggest(img: &RgbImage) -> Option<f32> {
    let f = (640.0 / img.width().max(img.height()) as f32).min(1.0);
    let (w, h) = (((img.width() as f32 * f) as u32).max(3), ((img.height() as f32 * f) as u32).max(3));
    let small = image::DynamicImage::ImageRgb8(image::imageops::thumbnail(img, w, h)).to_luma32f();
    let soft = image::imageops::blur(&small, 1.5);
    let at = |x: u32, y: u32| soft.get_pixel(x, y)[0] * 255.0;
    // edges that run nearly level, with the angle each one shows by itself
    let mut edges = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let (gx, gy) = ((at(x + 1, y) - at(x - 1, y)) / 2.0, (at(x, y + 1) - at(x, y - 1)) / 2.0);
            if gx.hypot(gy) > 2.0 {
                let slope = (-gx * gy.signum()).atan2(gy.abs()).to_degrees();
                if slope.abs() < MAX + 2.0 {
                    edges.push((x, y, slope));
                }
            }
        }
    }
    // for every angle the line that covers the most columns
    let (bin, off) = (2.0, w as f32 / 2.0 * 0.2);
    let bins = ((h as f32 + 2.0 * off) / bin) as usize + 1;
    let mut best = (0u32, 0.0f32, 0.0f32);
    for step in -40..=40 {
        let angle = step as f32 * MAX / 40.0;
        let t = angle.to_radians().tan();
        let mut seen = vec![false; bins * w as usize];
        let mut cover = vec![0u32; bins];
        for (x, y, slope) in &edges {
            if (slope - angle).abs() >= 2.0 {
                continue;
            }
            let b = ((*y as f32 - t * (*x as f32 - w as f32 / 2.0) + off) / bin) as usize;
            let i = b * w as usize + *x as usize;
            if b < bins && !seen[i] {
                seen[i] = true;
                cover[b] += 1;
            }
        }
        for (b, n) in cover.iter().enumerate() {
            if *n > best.0 {
                best = (*n, angle, (b as f32 * bin - off) / h as f32);
            }
        }
    }
    let (covered, slope, height) = best;
    let across = covered as f32 / w as f32;
    // an edge is a few pixels thick, so neighbouring angles cover as much: the exact one is the
    // straight line through the edge's pixels
    let (mut t, mut mid) = (slope.to_radians().tan(), height * h as f32 + bin / 2.0);
    for band in [7.0, 5.0, 3.0, 3.0] {
        let (mut n, mut sx, mut sy, mut sxx, mut sxy) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for (x, y, own) in &edges {
            let (x, y) = (*x as f32 - w as f32 / 2.0, *y as f32);
            if (y - t * x - mid).abs() < band && (own - slope).abs() < 2.5 {
                let (x, y) = (x as f64, y as f64);
                (n, sx, sy, sxx, sxy) = (n + 1.0, sx + x, sy + y, sxx + x * x, sxy + x * y);
            }
        }
        let d = n * sxx - sx * sx;
        if d <= 0.0 {
            return None;
        }
        t = ((n * sxy - sx * sy) / d) as f32;
        mid = ((sy - t as f64 * sx) / n) as f32;
    }
    let slope = (t.atan().to_degrees() * 10.0).round() / 10.0;
    (across >= 0.45 && (0.05..0.95).contains(&height) && (0.4..MAX).contains(&slope.abs())).then_some(-slope)
}

/// The turned copy of a photo, made if it is not there yet.
pub fn copy(paths: &Paths, p: &Photo) -> Result<std::path::PathBuf> {
    let file = paths.thumbs.join(format!("{}.straight{}.jpg", p.id, (p.tilt * 100.0).round() as i32));
    if !file.exists() {
        let img = turn(&render::open_photo(&paths.original(p))?, p.tilt);
        let part = paths.thumbs.join(format!("{}.{:x}.part", p.id, rand::random::<u64>()));
        std::fs::write(&part, render::jpeg(&img, 95)?)?;
        std::fs::rename(&part, &file)?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sky over sea, the line falling to the right by `deg`.
    fn sea(w: u32, h: u32, deg: f32) -> RgbImage {
        let t = deg.to_radians().tan();
        RgbImage::from_fn(w, h, |x, y| if (y as f32) < h as f32 * 0.4 + t * (x as f32 - w as f32 / 2.0) { Rgb([160, 200, 240]) } else { Rgb([40, 80, 130]) })
    }

    #[test]
    fn a_tilted_horizon_is_found_and_levelled() {
        for (w, h) in [(1200, 900), (900, 1200)] {
            for deg in [-6.0, -2.0, 3.75, 8.0] {
                let img = sea(w, h, deg);
                let tilt = suggest(&img).unwrap_or_else(|| panic!("{w}×{h}, {deg}°: nothing found"));
                assert!((tilt + deg).abs() < 0.25, "{deg}° gave {tilt}");
                let level = turn(&img, -deg);
                let edge = |x: u32| (0..level.height()).find(|y| level.get_pixel(x, *y)[0] < 100).unwrap() as i32;
                assert!((edge(3) - edge(level.width() - 4)).abs() <= 2, "{deg}° is not level afterwards");
            }
        }
    }

    #[test]
    fn nothing_is_suggested_without_a_tilted_line() {
        assert_eq!(suggest(&sea(1200, 900, 0.0)), None);
        assert_eq!(suggest(&RgbImage::from_pixel(1200, 900, Rgb([120; 3]))), None);
        assert_eq!(suggest(&RgbImage::from_fn(1200, 900, |x, _| Rgb([(x / 30 % 2 * 200) as u8; 3]))), None);
    }

    /// The turned picture keeps its shape and shows no empty corner.
    #[test]
    fn turning_leaves_no_corner_empty() {
        for deg in [-10.0, -3.0, 5.0, 10.0] {
            let out = turn(&sea(800, 600, 0.0), deg);
            assert!((out.width() as f32 / out.height() as f32 - 4.0 / 3.0).abs() < 0.01);
            // the corners come from inside the picture: nothing is repeated from its edge
            let (w, h, k) = (800f32, 600f32, left(800.0, 600.0, deg));
            let (s, c) = deg.to_radians().sin_cos();
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let (dx, dy) = (x * w * k / 2.0, y * h * k / 2.0);
                assert!((c * dx + s * dy).abs() <= w / 2.0 + 0.01 && (c * dy - s * dx).abs() <= h / 2.0 + 0.01);
            }
        }
        assert!(turn(&sea(6000, 300, 0.0), 1.0).width() <= 5120);
    }

    #[test]
    fn a_crop_stays_on_what_it_shows() {
        let c = Crop { x: 0.3, y: 0.35, w: 0.3, h: 0.2 };
        let there = moved(c, 4000.0, 3000.0, 0.0, 5.0);
        let back = moved(there, 4000.0, 3000.0, 5.0, 0.0);
        for (a, b) in [(c.x, back.x), (c.y, back.y), (c.w, back.w), (c.h, back.h)] {
            assert!((a - b).abs() < 0.001, "{c:?} came back as {back:?}");
        }
        assert!((there.w / there.h - 1.5).abs() < 0.001);
        // a mark in the middle of the crop is in the middle of the moved one
        let (mx, my) = (1800i32, 1350i32);
        let img = RgbImage::from_fn(4000, 3000, |x, y| if (x as i32 - mx).abs() < 20 && (y as i32 - my).abs() < 20 { Rgb([255, 0, 0]) } else { Rgb([0; 3]) });
        let out = turn(&img, 5.0);
        let at = |v: f32, len: u32| (v * len as f32) as u32;
        assert!(out.get_pixel(at(there.x + there.w / 2.0, out.width()), at(there.y + there.h / 2.0, out.height()))[0] > 200);
        let all = moved(Crop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, 4000.0, 3000.0, 0.0, 8.0);
        assert_eq!((all.x, all.y, all.w, all.h), (0.0, 0.0, 1.0, 1.0));
    }

    /// The angle is kept with the photo, its crops move along, old copies go, and the original stays.
    #[test]
    fn the_photo_is_shown_straight_and_the_original_stays() {
        let dir = std::env::temp_dir().join(format!("rahmen-tilt-{}", rand::random::<u64>()));
        let paths = Paths::new(&dir).unwrap();
        let db = Db::open(&dir.join("t.db")).unwrap();
        let bytes = render::jpeg(&sea(1200, 900, 4.0), 90).unwrap();
        let crate::library::Added::New(id) = crate::library::add_bytes(&db, &paths, &bytes, "sea.jpg", "test", None).unwrap() else { panic!("not new") };
        db.conn().execute("UPDATE photos SET crop_landscape='{\"x\":0.3,\"y\":0.3,\"w\":0.4,\"h\":0.3}' WHERE id=?", [id]).unwrap();
        let p = db.photo(id).unwrap();
        assert_eq!(paths.picture(&p), paths.original(&p));
        set(&db, &paths, &p, -4.0).unwrap();
        let q = db.photo(id).unwrap();
        assert_eq!((q.tilt, q.rev), (-4.0, p.rev + 1));
        assert!(q.crop_landscape.unwrap().w > 0.4);
        assert!(!paths.thumb(id).exists(), "the old thumbnail is gone");
        let straight = paths.picture(&q);
        assert_ne!(straight, paths.original(&q));
        assert_eq!(suggest(&render::open_photo(&straight).unwrap()), None);
        assert_eq!(std::fs::read(paths.original(&q)).unwrap(), bytes);
        set(&db, &paths, &q, 0.0).unwrap();
        assert!(!straight.exists());
        assert_eq!(paths.picture(&db.photo(id).unwrap()), paths.original(&p));
        drop(db);
        std::fs::remove_dir_all(&dir).ok();
    }
}
