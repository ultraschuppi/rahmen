//! The photo library on disk: originals, thumbnails, renders and the panel app package.

use anyhow::{bail, Result};
use rusqlite::params;
use std::path::{Path, PathBuf};

use crate::db::{now, Db, Photo};
use crate::render;

#[derive(Clone)]
pub struct Paths {
    pub data: PathBuf,
    pub originals: PathBuf,
    pub thumbs: PathBuf,
    pub renders: PathBuf,
    pub install: PathBuf,
}

impl Paths {
    pub fn new(data: &Path) -> Result<Paths> {
        let p = Paths {
            data: data.to_path_buf(),
            originals: data.join("originals"),
            thumbs: data.join("thumbs"),
            renders: data.join("renders"),
            install: data.join("install"),
        };
        for d in [&p.data, &p.originals, &p.thumbs, &p.renders, &p.install] {
            std::fs::create_dir_all(d)?;
        }
        Ok(p)
    }
    pub fn original(&self, p: &Photo) -> PathBuf {
        self.originals.join(&p.stored)
    }
    /// The photo as it is shown: the original, or its straightened copy. A webcam's picture
    /// changes under the same name and is never turned. Blocking the first time.
    pub fn picture(&self, p: &Photo) -> PathBuf {
        if p.tilt == 0.0 || p.webcam.is_some() {
            return self.original(p);
        }
        crate::straighten::copy(self, p).unwrap_or_else(|e| {
            tracing::warn!("photo {} cannot be straightened: {e}", p.id);
            self.original(p)
        })
    }
    pub fn thumb(&self, id: i64) -> PathBuf {
        self.thumbs.join(format!("{id}.jpg"))
    }
}

#[derive(Debug)]
pub enum Added {
    New(i64),
    Existing(i64),
}

/// Who a new picture comes from.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Giver {
    /// Somebody of the household (signed in, `rahmen import`): a picture in the trash comes
    /// back, and a JPEG too large to open whole is stored smaller.
    Person,
    /// An upload key: it undoes nothing the household deleted, and what is too large is refused.
    Key,
}

fn sniff_ext(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::Bmp => Some("bmp"),
        image::ImageFormat::Tiff => Some("tif"),
        _ => None,
    }
}

fn taken_at(bytes: &[u8]) -> Option<String> {
    let exif = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(bytes)).ok()?;
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTime] {
        if let Some(f) = exif.get_field(tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(ref v) = f.value {
                if let Some(s) = v.first() {
                    if let Ok(dt) = exif::DateTime::from_ascii(s) {
                        return Some(format!(
                            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
                            dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Stores a photo (deduplicated by content) and makes its thumbnail. Blocking: run off the async pool.
/// A picture that is there already comes back from the trash.
pub fn add_bytes(db: &Db, paths: &Paths, bytes: &[u8], filename: &str, source: &str, added_by: Option<&str>) -> Result<Added> {
    add_bytes_as(db, paths, bytes, filename, source, added_by, Giver::Person)
}

/// As `add_bytes`, for a picture from `giver`.
pub fn add_bytes_as(db: &Db, paths: &Paths, bytes: &[u8], filename: &str, source: &str, added_by: Option<&str>, giver: Giver) -> Result<Added> {
    let Some(ext) = sniff_ext(bytes) else {
        bail!(tr!("{filename}: not a picture format I can read (JPEG, PNG, WebP …)", "{filename}: kein Bildformat, das ich lesen kann (JPEG, PNG, WebP …)"))
    };
    let sha1 = sha1_smol::Sha1::from(bytes).digest().to_string();
    let existing = db.conn().query_row("SELECT id FROM photos WHERE sha1=?", [&sha1], |r| r.get::<_, i64>(0)).ok();
    if let Some(id) = existing {
        // re-adding a photo from the trash brings it back
        if giver == Giver::Person {
            db.conn().execute("UPDATE photos SET deleted_at=NULL WHERE id=?", [id])?;
        }
        return Ok(Added::Existing(id));
    }
    let mut stored = format!("{sha1}.{ext}");
    let tmp = paths.originals.join(&stored).with_extension("part");
    std::fs::write(&tmp, bytes)?;
    let mut shrunk_from = None;
    let img = match render::open_photo_within(&tmp, Some(render::limits())) {
        Ok(i) => {
            if let Err(e) = std::fs::rename(&tmp, paths.originals.join(&stored)) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            i
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            let too_large = e.downcast_ref::<render::TooLarge>().is_some();
            if !too_large || giver == Giver::Key {
                bail!("{filename}: {e}");
            }
            if ext != "jpg" {
                bail!(tr!(
                    "{filename}: {e}; only JPEG pictures this large are scaled down, so save it as JPEG",
                    "{filename}: {e}; nur so große JPEG-Bilder werden verkleinert, also als JPEG speichern"
                ));
            }
            // a panorama and the like: stored at the size it was opened at, upright, as JPEG
            let (img, full) = render::open_large_jpeg(bytes).map_err(|e| anyhow::anyhow!("{filename}: {e}"))?;
            stored = format!("{sha1}.jpg");
            let part = paths.originals.join(&stored).with_extension("part");
            let written = render::jpeg(&img, 92).and_then(|b| Ok(std::fs::write(&part, b)?)).and_then(|_| Ok(std::fs::rename(&part, paths.originals.join(&stored))?));
            if let Err(e) = written {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
            shrunk_from = Some(full);
            img
        }
    };
    let (w, h) = img.dimensions();
    let taken = taken_at(bytes);
    let id = {
        let c = db.conn();
        c.execute(
            "INSERT INTO photos(sha1, filename, stored, source, added_by, width, height, taken_at, added_at) \
             VALUES(?,?,?,?,?,?,?,?,?)",
            params![sha1, filename, stored, source, added_by, w, h, taken, now()],
        )?;
        c.last_insert_rowid()
    };
    // thumbnail from the already decoded image
    let s = (480.0 / w.max(h) as f32).min(1.0);
    let small = image::imageops::thumbnail(&img, ((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1));
    std::fs::write(paths.thumb(id), render::jpeg(&small, 80)?)?;
    match shrunk_from {
        Some((fw, fh)) => db.event("info", &trh!("Picture added: {filename} ({w}×{h}, scaled down from {fw}×{fh})", "Bild hinzugefügt: {filename} ({w}×{h}, verkleinert von {fw}×{fh})"), None),
        None => db.event("info", &trh!("Picture added: {filename} ({w}×{h})", "Bild hinzugefügt: {filename} ({w}×{h})"), None),
    }
    Ok(Added::New(id))
}

/// `rahmen import <files or folders>`: adds every picture found (folders with subfolders),
/// with crop suggestions as after an upload. Pictures already there are skipped.
pub fn import_cli(db: &Db, paths: &Paths, args: &[std::path::PathBuf]) -> Result<()> {
    fn walk(p: &Path, out: &mut Vec<std::path::PathBuf>) {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(p) {
                let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                v.sort();
                for e in v {
                    walk(&e, out);
                }
            }
        } else if p.is_file() {
            out.push(p.to_path_buf());
        }
    }
    let mut files = vec![];
    for a in args {
        if !a.exists() {
            let a = a.display();
            bail!(trh!("{a} not found", "{a} nicht gefunden"));
        }
        walk(a, &mut files);
    }
    let (mut new, mut old, mut bad) = (0, 0, 0);
    for f in &files {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        let bytes = match std::fs::read(f) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("{}: {e}", f.display());
                bad += 1;
                continue;
            }
        };
        if sniff_ext(&bytes).is_none() {
            continue; // not a picture: skip quietly (sidecar files, videos)
        }
        match add_bytes(db, paths, &bytes, &name, "import", None) {
            Ok(Added::New(id)) => {
                let _ = db.conn().execute("UPDATE photos SET reviewed=0 WHERE id=?", [id]);
                let _ = crate::cutout::suggest(db, paths, id);
                println!("+ {name}");
                new += 1;
            }
            Ok(Added::Existing(_)) => old += 1,
            Err(e) => {
                eprintln!("{e}");
                bad += 1;
            }
        }
    }
    if new > 0 {
        db.forget_planned_slots();
    }
    println!("{}", trh!("{new} pictures added, {old} were already there, {bad} could not be read", "{new} Bilder hinzugefügt, {old} waren schon da, {bad} ließen sich nicht lesen"));
    Ok(())
}

/// Deletes photos that were in the trash for more than 30 days, with their files.
pub fn purge_trash(db: &Db, paths: &Paths) {
    let old = db.photos(&format!("deleted_at IS NOT NULL AND deleted_at < {}", now() - 30 * 86400));
    for p in old {
        let _ = std::fs::remove_file(paths.original(&p));
        crate::straighten::forget(paths, p.id);
        let _ = db.conn().execute("DELETE FROM photos WHERE id=?", [p.id]);
        let _ = db.conn().execute("UPDATE slots SET photo_id=NULL WHERE photo_id=? AND served_at IS NULL", [p.id]);
        let _ = db.conn().execute("UPDATE occasions SET photo_id=NULL WHERE photo_id=?", [p.id]);
        let _ = db.conn().execute("DELETE FROM cutouts WHERE photo_id=?", [p.id]);
    }
}

/// The panel app package (.wgt) in install/, with its version and package id read from config.xml.
pub struct Package {
    pub file: String,
    pub size: u64,
    pub version: String,
    pub package_id: String,
}

pub fn package(paths: &Paths) -> Option<Package> {
    let entry = std::fs::read_dir(&paths.install)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "wgt"))
        .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
    let path = entry.path();
    let size = entry.metadata().ok()?.len();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).ok()?).ok()?;
    let mut xml = String::new();
    // A real config.xml is a few kB; an upload cannot make the server inflate more than 1 MB.
    std::io::Read::read_to_string(&mut std::io::Read::take(zip.by_name("config.xml").ok()?, 1 << 20), &mut xml).ok()?;
    let attr = |tag: &str, name: &str| -> Option<String> {
        let start = xml.find(tag)?;
        let rest = &xml[start..];
        let end = rest.find('>')?;
        let el = &rest[..end];
        let k = format!("{name}=\"");
        let i = el.find(&k)? + k.len();
        Some(el[i..].split('"').next()?.to_string())
    };
    let version = attr("<widget", "version")?;
    let package_id = attr("<tizen:application", "package")?;
    Some(Package { file: path.file_name()?.to_string_lossy().into_owned(), size, version, package_id })
}

pub fn sssp_config(p: &Package) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<widget>\n  <ver>{}</ver>\n  <size>{}</size>\n  <widgetname>{}</widgetname>\n  <webtype>tizen</webtype>\n</widget>\n",
        p.version, p.size, p.package_id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Db, Paths, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rahmen-lib-{}", rand::random::<u64>()));
        let paths = Paths::new(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        (db, paths, dir)
    }

    fn encoded(img: &image::RgbImage, format: image::ImageFormat) -> Vec<u8> {
        let mut out = vec![];
        img.write_to(&mut std::io::Cursor::new(&mut out), format).unwrap();
        out
    }

    /// A phone panorama: 16384 × 4096, 201 MB if it were opened whole.
    #[test]
    fn a_panorama_from_the_household_is_stored_smaller_a_key_gets_a_refusal() {
        let (db, paths, dir) = store();
        let (pw, ph) = (16384u32, 4096u32);
        assert!(pw as u64 * ph as u64 * 3 > render::MAX_ALLOC && pw > render::MAX_SIDE);
        let pano = image::RgbImage::from_fn(pw, ph, |x, y| image::Rgb([(x / 64) as u8, (y / 16) as u8, ((x + y) / 128) as u8]));
        let jpg = encoded(&pano, image::ImageFormat::Jpeg);
        drop(pano);

        // an upload key: refused, nothing stored
        let e = add_bytes_as(&db, &paths, &jpg, "pano.jpg", "upload", Some("iPhone"), Giver::Key).unwrap_err().to_string();
        assert!(e.contains("too large") || e.contains("zu groß"), "{e}");
        assert_eq!(std::fs::read_dir(&paths.originals).unwrap().count(), 0, "nothing left behind");

        // the household: opened at an eighth that fits, stored like that, with cutouts
        let Added::New(id) = add_bytes(&db, &paths, &jpg, "pano.jpg", "upload", None).unwrap() else { panic!("not added") };
        let p = db.photo(id).unwrap();
        assert_eq!((p.width, p.height), (8192, 2048));
        assert!(p.stored.ends_with(".jpg"));
        let stored = render::open_photo(&paths.original(&p)).unwrap();
        assert_eq!(stored.dimensions(), (8192, 2048));
        assert!(crate::cutout::suggest(&db, &paths, id).is_ok());
        // the same file again is the same picture
        assert!(matches!(add_bytes(&db, &paths, &jpg, "pano.jpg", "upload", None).unwrap(), Added::Existing(x) if x == id));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Formats that cannot be opened smaller stay refused, with a hint.
    #[test]
    fn a_huge_png_is_refused_with_a_hint() {
        let (db, paths, dir) = store();
        let png = encoded(&image::RgbImage::new(render::MAX_SIDE + 1, 8), image::ImageFormat::Png);
        let e = add_bytes(&db, &paths, &png, "wide.png", "upload", None).unwrap_err().to_string();
        assert!(e.contains("JPEG"), "{e}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
