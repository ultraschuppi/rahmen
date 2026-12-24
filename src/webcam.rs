//! Webcams: a still-image address that returns the current picture on every fetch
//! (e.g. `…/current/1920.jpg`). The household picks a camera and enters its address; the
//! server ships no search or scraper for webcam sites (issue #8).
//!
//! A webcam is a row in `photos` with `source = 'webcam'` and its settings in the `webcam`
//! column, so crop, rotation, favourites, pinning and the trash work as for any picture.
//! Its file is replaced on every fetch and `rev` goes up, which makes a new render key.
//! The scheduler fetches it shortly before the slot it is chosen for (`LEAD`); when that
//! fails or the picture is too dark (night, fog), the slot gets an ordinary photo.

use anyhow::{bail, Result};
use chrono::TimeZone;
use chrono_tz::Tz;
use image::RgbImage;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{now, Db, Photo};
use crate::library::Paths;
use crate::render;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Webcam {
    pub url: String,
    /// When it comes up, one of `WHEN`.
    #[serde(default = "default_when")]
    pub when: String,
    /// Last good fetch.
    #[serde(default)]
    pub fetched_at: Option<i64>,
    /// Last attempt, good or not (to space out retries).
    #[serde(default)]
    pub tried_at: Option<i64>,
    /// The last attempt's error, if it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The last good picture was too dark to show.
    #[serde(default)]
    pub dark: bool,
}

fn default_when() -> String {
    "empty".into()
}

/// "empty": only while there is no picture of one's own in rotation; "trip": on holiday days,
/// before the photos; "always": in turn with the photos, like one of them.
pub const WHEN: [&str; 3] = ["empty", "trip", "always"];

/// How long before a slot's wake-up its webcam picture is fetched.
pub const LEAD: i64 = 15 * 60;
/// Wait this long after a failed fetch before trying again.
const RETRY: i64 = 5 * 60;
const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Mean brightness (0–255) below which a picture counts as night.
const DARK: f32 = 45.0;

/// The settings key of a webcam address (unique in `photos.sha1`).
fn key(url: &str) -> String {
    format!("webcam-{}", sha1_smol::Sha1::from(url).digest())
}

fn check_url(url: &str) -> Result<String> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) || u.len() < 12 {
        bail!(tr!("Please give the full address of the webcam picture, starting with https://", "Bitte die vollständige Adresse des Webcam-Bilds angeben, beginnend mit https://"));
    }
    Ok(u.to_string())
}

fn check_when(when: &str) -> Result<()> {
    if !WHEN.contains(&when) {
        bail!(tr!("Unknown rule for the webcam: {when}", "Unbekannte Regel für die Webcam: {when}"));
    }
    Ok(())
}

/// Largest picture accepted (a 360° panorama is about 8000 px wide) and the memory its
/// decoding may take: a Pi 3 has 1 GB.
const MAX_SIDE: u32 = 8000;
const MAX_ALLOC: u64 = 150 * 1024 * 1024;
/// What is kept of it: the long side at most this (the panel is 2560 wide).
const KEEP_SIDE: u32 = 4096;

fn decode(bytes: &[u8]) -> Result<RgbImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    reader.limits(limits);
    let img = reader.decode()?.to_rgb8();
    let (w, h) = img.dimensions();
    if w.max(h) <= KEEP_SIDE {
        return Ok(img);
    }
    let s = KEEP_SIDE as f32 / w.max(h) as f32;
    let (nw, nh) = (((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1));
    Ok(image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle))
}

/// Loads the picture behind the address.
fn fetch(url: &str) -> Result<RgbImage> {
    let mut resp = crate::sources::guard::agent_for(url, 4).get(url).call().map_err(|e| anyhow::anyhow!(crate::sources::guard::explain(&e)))?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        bail!(tr!("HTTP {status} from the webcam", "HTTP {status} von der Webcam"));
    }
    let bytes = resp.body_mut().with_config().limit(MAX_BYTES).read_to_vec()?;
    let picture = matches!(
        image::guess_format(&bytes),
        Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png | image::ImageFormat::WebP | image::ImageFormat::Gif | image::ImageFormat::Bmp)
    );
    if !picture {
        bail!(tr!(
            "This address gives no picture. Use the address of the still image itself (often ending in .jpg), not the webcam's page.",
            "Unter dieser Adresse liegt kein Bild. Gemeint ist die Adresse des Standbilds selbst (endet oft auf .jpg), nicht die Seite der Webcam."
        ));
    }
    decode(&bytes)
}

fn mean_luma(img: &RgbImage) -> f32 {
    let n = (img.width() * img.height()).max(1) as f32;
    img.pixels().map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).sum::<f32>() / n
}

/// Writes the picture as the webcam's file (always JPEG) and its thumbnail. Returns whether it is dark.
fn store(paths: &Paths, id: i64, stored: &str, img: &RgbImage) -> Result<bool> {
    let path = paths.originals.join(stored);
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, render::jpeg(img, 92)?)?;
    std::fs::rename(&tmp, &path)?;
    let (w, h) = img.dimensions();
    let s = (480.0 / w.max(h) as f32).min(1.0);
    let small = image::imageops::thumbnail(img, ((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1));
    std::fs::write(paths.thumb(id), render::jpeg(&small, 80)?)?;
    // the crop editor's copy is made again from the new picture
    let _ = std::fs::remove_file(paths.thumbs.join(format!("{id}.edit.jpg")));
    Ok(mean_luma(&small) < DARK)
}

fn name_or_host(name: &str, url: &str) -> String {
    let n = name.trim();
    if !n.is_empty() {
        return n.chars().take(60).collect();
    }
    url.split("://").nth(1).and_then(|r| r.split(['/', '?', ':']).next()).unwrap_or("Webcam").to_string()
}

/// Adds a webcam after one good fetch. Returns its picture id.
pub fn add(db: &Db, paths: &Paths, name: &str, url: &str, when: &str, added_by: Option<&str>) -> Result<i64> {
    let url = check_url(url)?;
    check_when(when)?;
    let k = key(&url);
    let existing: Option<(i64, Option<i64>)> =
        db.conn().query_row("SELECT id, deleted_at FROM photos WHERE sha1=?", [&k], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((id, deleted)) = existing {
        if deleted.is_none() {
            bail!(tr!("This webcam is already there.", "Diese Webcam ist schon da."));
        }
        // added again from the trash: bring it back with the new settings
        db.conn().execute("UPDATE photos SET deleted_at=NULL WHERE id=?", [id])?;
        edit(db, paths, id, Some(name), None, Some(when))?;
        refresh(db, paths, &db.photo(id).ok_or_else(|| anyhow::anyhow!("webcam {id}"))?)?;
        return Ok(id);
    }
    let img = fetch(&url)?;
    let name = name_or_host(name, &url);
    let stored = format!("{k}.jpg");
    let (w, h) = img.dimensions();
    let cam = Webcam { url: url.clone(), when: when.into(), fetched_at: None, tried_at: None, error: None, dark: false };
    let id = {
        let c = db.conn();
        c.execute(
            "INSERT INTO photos(sha1, filename, stored, source, added_by, width, height, added_at, webcam) VALUES(?,?,?,'webcam',?,?,?,?,?)",
            params![k, name, stored, added_by, w, h, now(), serde_json::to_string(&cam)?],
        )?;
        c.last_insert_rowid()
    };
    keep(db, paths, id, &url, &img)?;
    db.event("info", &trh!("Webcam added: {name} ({w}×{h})", "Webcam hinzugefügt: {name} ({w}×{h})"), None);
    Ok(id)
}

/// Changes name, address or rule. A new address is fetched right away.
pub fn edit(db: &Db, paths: &Paths, id: i64, name: Option<&str>, url: Option<&str>, when: Option<&str>) -> Result<()> {
    let p = db.photo(id).filter(|p| p.webcam.is_some()).ok_or_else(|| anyhow::anyhow!(tr!("not a webcam", "keine Webcam")))?;
    let mut cam = p.webcam.clone().unwrap();
    if let Some(w) = when {
        check_when(w)?;
        cam.when = w.into();
    }
    // a new address is fetched once: only one that gives a picture is taken, and that picture is kept
    let mut fetched = None;
    if let Some(u) = url {
        let u = check_url(u)?;
        if u != cam.url {
            fetched = Some(fetch(&u)?);
            let k = key(&u);
            let taken: bool = db.conn().query_row("SELECT 1 FROM photos WHERE sha1=? AND id<>?", params![k, id], |_| Ok(())).optional()?.is_some();
            if taken {
                bail!(tr!("This webcam is already there.", "Diese Webcam ist schon da."));
            }
            db.conn().execute("UPDATE photos SET sha1=? WHERE id=?", params![k, id])?;
            cam.url = u;
        }
    }
    let name = name.map(|n| name_or_host(n, &cam.url)).unwrap_or(p.filename.clone());
    // only the edited fields: a fetch running meanwhile writes its own
    db.conn().execute(
        "UPDATE photos SET filename=?, webcam=json_set(webcam, '$.url', ?, '$.when', ?) WHERE id=?",
        params![name, cam.url, cam.when, id],
    )?;
    if let Some(img) = fetched {
        keep(db, paths, id, &cam.url, &img)?;
    }
    Ok(())
}

/// Stores a fetched picture and notes the good fetch. Writes only the fetch's own fields of
/// `webcam`, so an edit saved while the fetch ran stays; a picture from an address that was
/// changed meanwhile is dropped.
fn keep(db: &Db, paths: &Paths, id: i64, url: &str, img: &RgbImage) -> Result<bool> {
    let p = db.photo(id).ok_or_else(|| anyhow::anyhow!("webcam {id}"))?;
    if p.webcam.as_ref().map(|c| c.url.as_str()) != Some(url) {
        bail!(tr!("The webcam's address was changed meanwhile.", "Die Adresse der Webcam wurde inzwischen geändert."));
    }
    let dark = store(paths, id, &p.stored, img)?;
    let (w, h) = img.dimensions();
    let t = now();
    db.conn().execute(
        "UPDATE photos SET width=?, height=?, rev=rev+1, \
         webcam=json_set(webcam, '$.fetched_at', ?, '$.tried_at', ?, '$.error', NULL, '$.dark', json(?)) WHERE id=?",
        params![w, h, t, t, if dark { "true" } else { "false" }, id],
    )?;
    Ok(dark)
}

/// Fetches the current picture. Ok(true) when it came but is too dark to show.
pub fn refresh(db: &Db, paths: &Paths, p: &Photo) -> Result<bool> {
    let Some(cam) = &p.webcam else { bail!("picture {} is no webcam", p.id) };
    match fetch(&cam.url).and_then(|img| keep(db, paths, p.id, &cam.url, &img)) {
        Ok(dark) => Ok(dark),
        Err(e) => {
            db.conn().execute(
                "UPDATE photos SET webcam=json_set(webcam, '$.tried_at', ?, '$.error', ?) WHERE id=?",
                params![now(), e.to_string(), p.id],
            )?;
            Err(e)
        }
    }
}

/// Whether it is time to fetch a webcam for a slot waking at `wake`: inside the lead time,
/// not fetched in it yet, and not tried just now.
pub fn due(cam: &Webcam, wake: i64, t: i64) -> bool {
    let window = wake - LEAD;
    t >= window && cam.fetched_at.is_none_or(|f| f < window) && cam.tried_at.is_none_or(|f| f <= t - RETRY)
}

/// "Name · 07:30" (with the date when the picture is older than half a day): drawn on the picture.
pub fn caption(p: &Photo, tz: Tz) -> Option<String> {
    let at = p.webcam.as_ref()?.fetched_at?;
    let local = tz.timestamp_opt(at, 0).single()?;
    let time = local.format("%H:%M").to_string();
    let when = if now() - at > 12 * 3600 {
        let date = local.format(&trh!("%d/%m", "%d.%m.")).to_string();
        format!("{date} {time}")
    } else {
        time
    };
    Some(format!("{} · {when}", p.filename))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam(fetched: Option<i64>, tried: Option<i64>) -> Webcam {
        Webcam { url: "https://example.org/cam.jpg".into(), when: "empty".into(), fetched_at: fetched, tried_at: tried, error: None, dark: false }
    }

    #[test]
    fn fetched_once_per_slot() {
        let wake = 100_000;
        // too early
        assert!(!due(&cam(None, None), wake, wake - LEAD - 1));
        // in the lead time, never fetched
        assert!(due(&cam(None, None), wake, wake - LEAD + 10));
        // fetched before the lead time: again
        assert!(due(&cam(Some(wake - 3600), Some(wake - 3600)), wake, wake - 60));
        // fetched in it: not again
        assert!(!due(&cam(Some(wake - 300), Some(wake - 300)), wake, wake - 60));
        // failed a minute ago: wait
        assert!(!due(&cam(Some(wake - 3600), Some(wake - 120)), wake, wake - 60));
    }

    #[test]
    fn names_and_addresses() {
        assert_eq!(name_or_host("", "https://cams.example.org/a/current/1920.jpg"), "cams.example.org");
        assert_eq!(name_or_host(" Gipfel ", "https://x.org/a.jpg"), "Gipfel");
        assert!(check_url("ftp://x.org/a.jpg").is_err());
        assert!(check_url("https://x.org/a.jpg").is_ok());
        assert_ne!(key("https://a.org/1.jpg"), key("https://a.org/2.jpg"));
    }

    #[test]
    fn big_pictures_are_shrunk_or_refused() {
        let png = |w, h| {
            let mut b = vec![];
            RgbImage::new(w, h).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
            b
        };
        assert_eq!(decode(&png(5000, 100)).unwrap().dimensions(), (4096, 81));
        assert_eq!(decode(&png(1920, 1080)).unwrap().dimensions(), (1920, 1080));
        assert!(decode(&png(MAX_SIDE + 1, 10)).is_err());
    }

    #[test]
    fn night_is_dark() {
        assert!(mean_luma(&RgbImage::from_pixel(8, 8, image::Rgb([10, 12, 20]))) < DARK);
        assert!(mean_luma(&RgbImage::from_pixel(8, 8, image::Rgb([200, 210, 230]))) >= DARK);
    }
}
