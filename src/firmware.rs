//! Firmware for the small panels (`firmware/`): the image the server hands to a panel over
//! Wi-Fi, and which build it is.
//!
//! An image lies in the data folder as `firmware/<kind>.bin`. A server from a release fetches
//! the one that belongs to its version by itself; with a self-built server, put the file there
//! (`firmware/out/rahmen-firmware-<kind>.bin`). The firmware carries its build name as plain
//! text behind a marker, so no side file is needed. A panel is offered the image only when its
//! build number is higher than the panel's own, so a panel flashed with something newer by
//! hand is left alone.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{anyhow, Result};
use axum::body::Bytes;
use sha2::{Digest, Sha256};

use crate::library::Paths;
use crate::update;

/// Must match `BUILD_MARKER` in `firmware/src/ota.rs`.
const MARKER: &[u8] = b"rahmen-fw-build:";
/// First byte of every ESP image, bootloaders included.
const IMAGE_MAGIC: u8 = 0xE9;
/// What an application image carries behind its two headers (`ESP_APP_DESC_MAGIC_WORD`). The
/// full image for a first install starts with the bootloader and has something else there; a
/// panel could never install it over Wi-Fi.
const APP_MAGIC: [u8; 4] = [0x32, 0x54, 0xCD, 0xAB];
const APP_MAGIC_AT: usize = 32;
/// kv: the version whose release has no firmware, so GitHub is not asked for it again.
const KV_NONE: &str = "firmware.none";
/// The two firmware slots of a panel hold 4 MB each.
const MAX_IMAGE: u64 = 4 * 1024 * 1024;

/// The web installer for new panels: the repository's GitHub Pages site (release.yml).
pub fn installer_url() -> String {
    let (owner, repo) = update::REPO.split_once('/').unwrap_or((update::REPO, ""));
    format!("https://{owner}.github.io/{repo}/")
}

#[derive(Clone)]
pub struct Image {
    /// E.g. `0.6.1-b1766500000`; what a panel running this image reports as `fw`.
    pub build: String,
    pub bytes: Bytes,
}

/// The build's name, if these bytes are an application image a panel can install.
fn application(bytes: &[u8]) -> Option<String> {
    let app = bytes.first() == Some(&IMAGE_MAGIC) && bytes.get(APP_MAGIC_AT..APP_MAGIC_AT + 4) == Some(&APP_MAGIC[..]);
    build_name(bytes).filter(|_| app)
}

pub fn path(paths: &Paths, kind: &str) -> PathBuf {
    paths.data.join("firmware").join(format!("{kind}.bin"))
}

/// The image on offer for this kind of panel, if there is a valid one. Read again only when
/// the file changed.
pub fn image(paths: &Paths, kind: &str) -> Option<Image> {
    type Seen = (PathBuf, SystemTime, u64, Option<Image>);
    static CACHE: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
    let file = path(paths, kind);
    let meta = std::fs::metadata(&file).ok()?;
    let (changed, len) = (meta.modified().ok()?, meta.len());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, _, image)) = cache.iter().find(|(p, c, l, _)| *p == file && *c == changed && *l == len) {
        return image.clone();
    }
    let image = (len <= MAX_IMAGE).then(|| std::fs::read(&file).ok()).flatten().and_then(|bytes| {
        let build = application(&bytes)?;
        Some(Image { build, bytes: bytes.into() })
    });
    if image.is_none() {
        tracing::warn!("{} is not a firmware image for updates (the -full.bin is for a first install)", file.display());
    }
    cache.retain(|(p, ..)| *p != file);
    cache.push((file, changed, len, image.clone()));
    image
}

/// The build's name, if these bytes are a full image for a first install (`-full.bin`):
/// bootloader first, the application with its name further in.
pub(crate) fn full_image(bytes: &[u8]) -> Option<String> {
    build_name(bytes).filter(|_| bytes.first() == Some(&IMAGE_MAGIC) && application(bytes).is_none())
}

fn build_name(image: &[u8]) -> Option<String> {
    let start = image.windows(MARKER.len()).position(|w| w == MARKER)? + MARKER.len();
    let len = image[start..].iter().position(|b| *b == 0)?;
    let name = std::str::from_utf8(&image[start..start + len]).ok()?;
    let plain = !name.is_empty() && name.len() <= 40 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b));
    plain.then(|| name.to_owned())
}

/// The number behind `-b` in a build name: when it was built.
fn number(build: &str) -> Option<u64> {
    build.rsplit_once("-b")?.1.parse().ok()
}

/// The build to offer a panel that runs `running`, if the image here is newer.
pub fn offer(paths: &Paths, kind: &str, running: Option<&str>) -> Option<String> {
    let image = image(paths, kind)?;
    (number(&image.build)? > number(running?)?).then_some(image.build)
}

/// Fetches the images that belong to this server's version from its release, for the kinds
/// given, unless they are here already. Only a server from a release does this. Runs on a
/// thread of its own, one at a time: a slow download must not hold up the worker.
pub fn keep_current(st: &crate::Shared, kinds: Vec<&'static str>) {
    let (db, paths) = (&st.db, &st.paths);
    static BUSY: AtomicBool = AtomicBool::new(false);
    let version = update::CURRENT;
    if update::ASSET.is_none() || kinds.is_empty() || db.get_kv(KV_NONE).as_deref() == Some(version) {
        return;
    }
    let missing: Vec<&str> = kinds.into_iter().filter(|k| image(paths, k).is_none_or(|i| !i.build.starts_with(&format!("{version}-b")))).collect();
    if missing.is_empty() || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let st = st.clone();
    std::thread::spawn(move || {
        let db = &st.db;
        match fetch(&st.paths, &missing) {
            Ok(()) => {}
            // A release may come without firmware (its build is allowed to fail): say so once.
            Err(Fetch::NotInRelease) => {
                let _ = db.set_kv(KV_NONE, version);
                db.event(
                    "warn",
                    &trh!(
                        "Version {version} came without firmware for small panels; they keep the one they have.",
                        "Version {version} kam ohne Firmware für kleine Panels; sie behalten ihre bisherige."
                    ),
                    None,
                );
            }
            // Anything else may be the network: the next hour tries again.
            Err(Fetch::Failed(e)) => tracing::warn!("panel firmware not fetched: {e:#}"),
        }
        BUSY.store(false, Ordering::SeqCst);
    });
}

pub(crate) enum Fetch {
    NotInRelease,
    Failed(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for Fetch {
    fn from(e: E) -> Self {
        Fetch::Failed(e.into())
    }
}

/// A file of this version's release, checked against the release's `SHA256SUMS-firmware`.
pub(crate) fn from_release(asset: &str, limit: u64) -> Result<Vec<u8>, Fetch> {
    let version = update::CURRENT;
    let base = format!("https://github.com/{}/releases/download/v{version}", update::REPO);
    let sums = match update::download(&format!("{base}/SHA256SUMS-firmware"), 64 * 1024) {
        Ok(bytes) => String::from_utf8(bytes)?,
        Err(e) if not_found(&e) => return Err(Fetch::NotInRelease),
        Err(e) => return Err(e.into()),
    };
    let want = sums
        .lines()
        .find_map(|l| {
            let mut p = l.split_whitespace();
            let (h, n) = (p.next()?, p.next()?);
            (n.trim_start_matches('*') == asset).then(|| h.to_lowercase())
        })
        .ok_or(Fetch::NotInRelease)?;
    let bytes = update::download(&format!("{base}/{asset}"), limit)?;
    let got = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    if got != want {
        return Err(anyhow!("{asset}: checksum does not match").into());
    }
    Ok(bytes)
}

fn fetch(paths: &Paths, missing: &[&str]) -> Result<(), Fetch> {
    // a board whose build failed is not in the release: the others still get theirs
    let mut absent = false;
    for &kind in missing {
        let asset = format!("rahmen-firmware-{kind}.bin");
        let bytes = match from_release(&asset, MAX_IMAGE) {
            Err(Fetch::NotInRelease) => {
                absent = true;
                continue;
            }
            other => other?,
        };
        let Some(build) = application(&bytes) else {
            return Err(anyhow!("{asset} is not a firmware image").into());
        };
        let file = path(paths, kind);
        std::fs::create_dir_all(file.parent().unwrap())?;
        let part = file.with_extension("part");
        std::fs::write(&part, &bytes)?;
        std::fs::rename(&part, &file)?;
        tracing::info!("firmware for {kind} fetched: {build}");
    }
    if absent { Err(Fetch::NotInRelease) } else { Ok(()) }
}

/// Whether a download failed because the file is not there (and not the network).
fn not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<update::NotThere>().is_some()
}

/// Whether the installer page is published (GitHub Pages has to be switched on for the
/// repository). Asked once an hour until it is there; the web app links to it only then.
pub fn installer_published() -> bool {
    static THERE: AtomicBool = AtomicBool::new(false);
    static ASKED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    if THERE.load(Ordering::Relaxed) {
        return true;
    }
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if asked.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(3600)) {
        *asked = Some(std::time::Instant::now());
        std::thread::spawn(|| {
            if update::download(&installer_url(), 256 * 1024).is_ok() {
                THERE.store(true, Ordering::Relaxed);
            }
        });
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As much of an application image as the server looks at.
    fn app(build: &str) -> Vec<u8> {
        let mut image = vec![0u8; APP_MAGIC_AT];
        image[0] = IMAGE_MAGIC;
        image.extend(APP_MAGIC);
        image.extend(format!("..rahmen-fw-build:{build}\0..").bytes());
        image
    }

    #[test]
    fn finds_the_build_name() {
        assert_eq!(build_name(b"\xE9..rahmen-fw-build:0.6.1-b17\0..").as_deref(), Some("0.6.1-b17"));
        assert_eq!(application(&app("0.6.1-b17")).as_deref(), Some("0.6.1-b17"));
        // the full image for a first install starts with the bootloader
        let mut full = app("0.6.1-b17");
        full[APP_MAGIC_AT] = 0x50;
        assert_eq!(application(&full), None);
        assert_eq!(application(b"\xE9"), None);
        assert_eq!(build_name(b"\xE9 no marker here"), None);
        assert_eq!(build_name(b"rahmen-fw-build:never ends"), None);
        assert_eq!(build_name(b"rahmen-fw-build:bad name\r\n\0"), None);
    }

    #[test]
    fn offers_only_what_is_newer() {
        let dir = std::env::temp_dir().join(format!("rahmen-fw-{}", rand::random::<u64>()));
        let paths = Paths::new(&dir).unwrap();
        assert_eq!(offer(&paths, "seeed_e1002", Some("0.6.0-b100")), None);
        std::fs::create_dir_all(dir.join("firmware")).unwrap();
        std::fs::write(path(&paths, "seeed_e1002"), app("0.6.1-b200")).unwrap();
        assert_eq!(offer(&paths, "seeed_e1002", Some("0.6.0-b100")).as_deref(), Some("0.6.1-b200"));
        // the same build, a newer one flashed by hand, or a panel that does not say: nothing
        assert_eq!(offer(&paths, "seeed_e1002", Some("0.6.1-b200")), None);
        assert_eq!(offer(&paths, "seeed_e1002", Some("0.7.0-b300")), None);
        assert_eq!(offer(&paths, "seeed_e1002", Some("something")), None);
        assert_eq!(offer(&paths, "seeed_e1002", None), None);
        assert_eq!(offer(&paths, "other", Some("0.6.0-b100")), None);
        // not an image: nothing on offer
        std::fs::write(path(&paths, "seeed_e1002"), b"<html>rahmen-fw-build:9.9.9-b999\0").unwrap();
        assert_eq!(offer(&paths, "seeed_e1002", Some("0.6.0-b100")), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
