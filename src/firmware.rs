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
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use anyhow::{anyhow, bail, Result};
use sha2::{Digest, Sha256};

use crate::library::Paths;
use crate::update;

/// Must match `BUILD_MARKER` in `firmware/src/ota.rs`.
const MARKER: &[u8] = b"rahmen-fw-build:";
/// First byte of every ESP application image.
const IMAGE_MAGIC: u8 = 0xE9;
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
    pub bytes: Arc<Vec<u8>>,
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
        let build = build_name(&bytes).filter(|_| bytes.first() == Some(&IMAGE_MAGIC))?;
        Some(Image { build, bytes: Arc::new(bytes) })
    });
    if image.is_none() {
        tracing::warn!("{} is not a firmware image", file.display());
    }
    cache.retain(|(p, ..)| *p != file);
    cache.push((file, changed, len, image.clone()));
    image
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
/// given, unless they are here already. Only a server from a release does this.
pub fn keep_current(paths: &Paths, kinds: &[&str]) -> Result<()> {
    if update::ASSET.is_none() {
        return Ok(());
    }
    let version = update::CURRENT;
    let missing: Vec<&str> = kinds.iter().copied().filter(|k| image(paths, k).is_none_or(|i| !i.build.starts_with(&format!("{version}-b")))).collect();
    if missing.is_empty() {
        return Ok(());
    }
    let base = format!("https://github.com/{}/releases/download/v{version}", update::REPO);
    let sums = String::from_utf8(update::download(&format!("{base}/SHA256SUMS-firmware"), 64 * 1024)?)?;
    for kind in missing {
        let asset = format!("rahmen-firmware-{kind}.bin");
        let want = sums
            .lines()
            .find_map(|l| {
                let mut p = l.split_whitespace();
                let (h, n) = (p.next()?, p.next()?);
                (n.trim_start_matches('*') == asset).then(|| h.to_lowercase())
            })
            .ok_or_else(|| anyhow!("{asset} is missing in version {version}"))?;
        let bytes = update::download(&format!("{base}/{asset}"), MAX_IMAGE)?;
        let got = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
        if got != want {
            bail!("{asset}: checksum does not match");
        }
        if bytes.first() != Some(&IMAGE_MAGIC) || build_name(&bytes).is_none() {
            bail!("{asset} is not a firmware image");
        }
        let file = path(paths, kind);
        std::fs::create_dir_all(file.parent().unwrap())?;
        let part = file.with_extension("part");
        std::fs::write(&part, &bytes)?;
        std::fs::rename(&part, &file)?;
        tracing::info!("firmware for {kind} fetched: {}", build_name(&bytes).unwrap_or_default());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_build_name() {
        assert_eq!(build_name(b"\xE9..rahmen-fw-build:0.6.1-b17\0..").as_deref(), Some("0.6.1-b17"));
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
        std::fs::write(path(&paths, "seeed_e1002"), b"\xE9..rahmen-fw-build:0.6.1-b200\0..").unwrap();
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
