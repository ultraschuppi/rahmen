//! Installing the firmware on a new small panel from the web app itself (Settings › Frame).
//!
//! The browser flashes over USB with ESP Web Tools, the same as the installer page of the
//! repository (`firmware/installer/`). A browser allows that only on a page it trusts, which
//! means https or localhost: the web app offers it there and links to the installer page
//! everywhere else.
//!
//! Two things are needed, and both are fetched when somebody asks for them, not before:
//!
//! - ESP Web Tools, from the npm registry in exactly the version and with the checksum that
//!   `firmware/installer/tools.sh` names, so there is one place to change it;
//! - the full image of a board (bootloader, partition table, application) as
//!   `<data>/firmware/<kind>-full.bin`. A server from a release fetches the one of its
//!   version; with a self-built server, put `firmware/out/rahmen-firmware-<kind>-full.bin`
//!   there.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha512};

use crate::firmware::{self, Fetch};
use crate::library::Paths;
use crate::{panels, update};

/// Where the version and checksum of ESP Web Tools are written down.
const PIN: &str = include_str!("../firmware/installer/tools.sh");
/// The packed package is a quarter of a megabyte, unpacked a little over half of one.
const MAX_PACKED: u64 = 2 * 1024 * 1024;
const MAX_UNPACKED: u64 = 8 * 1024 * 1024;
/// A full image without padding is the application plus 64 kB in front of it.
const MAX_FULL: u64 = 8 * 1024 * 1024;
/// The file of ESP Web Tools a page loads; it loads the others itself.
const ENTRY: &str = "install-button.js";

/// kv: until when (Unix time) the panel somebody is installing from the web app is expected.
const KV_EXPECTS: &str = "installer.expects";
/// Flashing takes two minutes, typing the Wi-Fi password as long as it takes.
pub const EXPECT_S: i64 = 15 * 60;

/// Somebody signed in pressed "Install" in the web app: the next new panel that reports within
/// `EXPECT_S` is theirs and is connected without asking again.
pub fn expect(db: &crate::db::Db) -> Result<()> {
    db.set_kv(KV_EXPECTS, &(crate::db::now() + EXPECT_S).to_string())
}

/// The person left the page or gave up: nothing is expected any more.
pub fn expect_no_more(db: &crate::db::Db) -> Result<()> {
    db.conn().execute("DELETE FROM settings WHERE key=?", [KV_EXPECTS])?;
    Ok(())
}

/// Whether a panel first seen at this time is the one expected. Only a panel that turned up
/// after the press is: one that was waiting before would report sooner than the new one is
/// flashed and take its place. Asking uses the press up: it connects one panel.
pub fn expected(db: &crate::db::Db, first_seen: Option<i64>) -> bool {
    let Some(first_seen) = first_seen else { return false };
    let used = db.conn().execute(
        "DELETE FROM settings WHERE key=? AND CAST(value AS INTEGER) > ? AND CAST(value AS INTEGER) - ? <= ?",
        rusqlite::params![KV_EXPECTS, crate::db::now(), EXPECT_S, first_seen],
    );
    used == Ok(1)
}

/// Version and checksum (sha512, base64) of ESP Web Tools, as `tools.sh` has them.
fn pin() -> Option<(&'static str, &'static str)> {
    let line = |key: &str| PIN.lines().find_map(|l| l.strip_prefix(key)).map(str::trim).filter(|v| !v.is_empty());
    Some((line("version=")?, line("sha512=")?))
}

/// A file name that is one plain name and nothing else: no folders, no dots in front.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.len() <= 80 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
}

fn tools_dir(paths: &Paths) -> Option<PathBuf> {
    let (version, _) = pin()?;
    plain(version).then(|| paths.data.join("installer").join(format!("esp-web-tools-{version}")))
}

/// The JavaScript files of a packed npm package that lie in `package/dist/web/`.
fn unpack(packed: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(packed).take(MAX_UNPACKED + 1).read_to_end(&mut tar)?;
    if tar.len() as u64 > MAX_UNPACKED {
        bail!("package is larger than expected");
    }
    let text = |b: &[u8]| String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).into_owned();
    let mut files = Vec::new();
    let mut at = 0;
    while let Some(head) = tar.get(at..at + 512) {
        if head.iter().all(|b| *b == 0) {
            break;
        }
        let size = usize::from_str_radix(text(&head[124..136]).trim(), 8).context("package: size of a file")?;
        let (prefix, name) = (text(&head[345..500]), text(&head[..100]));
        let path = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let body = tar.get(at + 512..at + 512 + size).ok_or_else(|| anyhow!("package ends in the middle of a file"))?;
        // '0' or nothing is a file; folders, links and extended headers are passed over
        if matches!(head[156], b'0' | 0) {
            if let Some(file) = path.strip_prefix("package/dist/web/").filter(|f| plain(f) && f.ends_with(".js")) {
                files.push((file.to_owned(), body.to_vec()));
            }
        }
        at += 512 + size.div_ceil(512) * 512;
    }
    if !files.iter().any(|(name, _)| name == ENTRY) {
        bail!("package has no {ENTRY}");
    }
    Ok(files)
}

/// Makes sure ESP Web Tools lies in the data folder, fetching it once.
fn tools(paths: &Paths) -> Result<()> {
    let (version, want) = pin().ok_or_else(|| anyhow!("tools.sh names no version"))?;
    let dir = tools_dir(paths).ok_or_else(|| anyhow!("tools.sh names no plain version"))?;
    if dir.join(ENTRY).is_file() {
        return Ok(());
    }
    let packed = update::download(&format!("https://registry.npmjs.org/esp-web-tools/-/esp-web-tools-{version}.tgz"), MAX_PACKED)?;
    let got = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(&packed));
    if got != want {
        bail!("esp-web-tools {version}: checksum does not match");
    }
    let files = unpack(&packed)?;
    // written next to its place and moved there whole, so a half one is never served
    let part = dir.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part)?;
    for (name, bytes) in &files {
        std::fs::write(part.join(name), bytes)?;
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&part, &dir)?;
    // an earlier version's folder is of no use any more
    for old in std::fs::read_dir(dir.parent().unwrap()).into_iter().flatten().flatten().map(|e| e.path()) {
        if old != dir && old.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("esp-web-tools-")) {
            let _ = std::fs::remove_dir_all(old);
        }
    }
    tracing::info!("ESP Web Tools {version} fetched ({} files)", files.len());
    Ok(())
}

fn full_path(paths: &Paths, kind: &str) -> PathBuf {
    paths.data.join("firmware").join(format!("{kind}-full.bin"))
}

/// The build of the full image that lies here for this kind, if there is one.
fn full_here(paths: &Paths, kind: &str) -> Option<String> {
    let file = full_path(paths, kind);
    let len = std::fs::metadata(&file).ok()?.len();
    (len <= MAX_FULL).then(|| std::fs::read(&file).ok()).flatten().and_then(|bytes| firmware::full_image(&bytes))
}

/// Makes sure the full image for this kind lies in the data folder and says which build it is.
fn full(paths: &Paths, kind: &str) -> Result<String> {
    let here = full_here(paths, kind);
    let version = update::CURRENT;
    if update::ASSET.is_none() {
        // a self-built server serves what was put there
        return here.ok_or_else(|| {
            anyhow!(tr!(
                "This server was built by hand and has no firmware to install: put firmware/out/rahmen-firmware-{kind}-full.bin into its data folder as firmware/{kind}-full.bin.",
                "Dieser Server ist selbst gebaut und hat keine Firmware zum Installieren: firmware/out/rahmen-firmware-{kind}-full.bin als firmware/{kind}-full.bin in seinen Datenordner legen."
            ))
        });
    }
    if let Some(build) = here.as_ref().filter(|b| b.starts_with(&format!("{version}-b"))) {
        return Ok(build.clone());
    }
    let asset = format!("rahmen-firmware-{kind}-full.bin");
    let fetched = firmware::from_release(&asset, MAX_FULL).and_then(|bytes| {
        let build = firmware::full_image(&bytes).ok_or_else(|| anyhow!("{asset} is not a full firmware image"))?;
        let file = full_path(paths, kind);
        std::fs::create_dir_all(file.parent().unwrap())?;
        let part = file.with_extension("part");
        std::fs::write(&part, &bytes)?;
        std::fs::rename(&part, &file)?;
        tracing::info!("full firmware for {kind} fetched: {build}");
        Ok(build)
    });
    match (fetched, here) {
        (Ok(build), _) => Ok(build),
        // an older one does as well: the panel updates itself from this server afterwards
        (Err(_), Some(build)) => Ok(build),
        (Err(Fetch::NotInRelease), None) => Err(anyhow!(tr!(
            "Version {version} came without firmware for this panel.",
            "Version {version} kam ohne Firmware für dieses Panel."
        ))),
        (Err(Fetch::Failed(e)), None) => Err(e.context(tr!("The firmware could not be fetched", "Die Firmware ließ sich nicht holen"))),
    }
}

/// Everything the web app needs to install a panel: fetched if it is not here yet. One at a
/// time, so two open pages do not download the same files into each other.
pub fn prepare(paths: &Paths) -> Result<Value> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    tools(paths).map_err(|e| e.context(tr!("The installer could not be fetched", "Der Installer ließ sich nicht holen")))?;
    let mut boards = Vec::new();
    let mut failed = None;
    for p in panels::ALL.iter().filter(|p| p.firmware) {
        match full(paths, p.kind) {
            Ok(build) => boards.push(json!({ "kind": p.kind, "name": p.name, "build": build, "manifest": format!("/installer/{}.json", p.kind) })),
            Err(e) => failed = Some(e),
        }
    }
    match (boards.is_empty(), failed) {
        (true, Some(e)) => Err(e),
        (true, None) => bail!("no panel runs our firmware"),
        // the version is part of the address: a browser may keep these files, and after a
        // change of version it must not mix the old entry with the new parts
        _ => Ok(json!({ "tools": format!("/installer/tools/{}/{ENTRY}", pin().map_or("", |p| p.0)), "boards": boards })),
    }
}

/// What ESP Web Tools wants to know about a board's image (as `firmware/build.sh` writes it
/// for the installer page).
pub fn manifest(paths: &Paths, kind: &str) -> Option<Value> {
    let p = panels::ALL.iter().find(|p| p.firmware && p.kind == kind)?;
    let build = full_here(paths, p.kind)?;
    Some(json!({
        "name": "rahmen",
        "version": build,
        "new_install_prompt_erase": true,
        "new_install_improv_wait_time": 20,
        "builds": [{ "chipFamily": "ESP32-S3", "parts": [{ "path": format!("/installer/{}-full.bin", p.kind), "offset": 0 }] }],
    }))
}

/// A board's full image, by the file name the manifest gives.
pub fn image(paths: &Paths, file: &str) -> Option<Vec<u8>> {
    let kind = file.strip_suffix("-full.bin")?;
    let p = panels::ALL.iter().find(|p| p.firmware && p.kind == kind)?;
    full_here(paths, p.kind)?;
    std::fs::read(full_path(paths, p.kind)).ok()
}

/// A file of ESP Web Tools, in the version this server uses.
pub fn tool(paths: &Paths, version: &str, file: &str) -> Option<Vec<u8>> {
    let dir = tools_dir(paths)?;
    (pin()?.0 == version && plain(file) && file.ends_with(".js")).then(|| std::fs::read(Path::new(&dir).join(file)).ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A packed package with these files, as npm makes them.
    fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (path, body) in files {
            let mut head = [0u8; 512];
            head[..path.len()].copy_from_slice(path.as_bytes());
            head[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
            head[156] = b'0';
            tar.extend(head);
            tar.extend(*body);
            tar.resize(tar.len().div_ceil(512) * 512, 0);
        }
        tar.extend([0u8; 1024]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn the_pin_is_read_from_tools_sh() {
        let (version, sum) = pin().unwrap();
        assert!(plain(version) && version.split('.').count() == 3, "{version}");
        // sha512 in base64 is 88 characters
        assert_eq!(sum.len(), 88);
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(sum).unwrap().len(), 64);
    }

    #[test]
    fn unpacks_only_the_scripts_of_the_web_build() {
        let long = vec![b'x'; 700];
        let files = unpack(&package(&[
            ("package/package.json", b"{}"),
            ("package/dist/web/install-button.js", b"button"),
            ("package/dist/web/chunk-A_b9.js", &long),
            ("package/dist/web/../../../evil.js", b"no"),
            ("package/dist/web/sub/deep.js", b"no"),
            ("package/dist/web/.hidden.js", b"no"),
            ("package/dist/web/page.html", b"no"),
            ("package/dist/install-button.js", b"no"),
        ]))
        .unwrap();
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["install-button.js", "chunk-A_b9.js"]);
        assert_eq!(files[0].1, b"button");
        assert_eq!(files[1].1, long);
        // without the file a page loads, it is not the package we expect
        assert!(unpack(&package(&[("package/dist/web/other.js", b"x")])).is_err());
        assert!(unpack(b"not a package").is_err());
        // a long path comes in two parts
        let mut tar = vec![0u8; 512];
        tar[..17].copy_from_slice(b"install-button.js");
        tar[124..135].copy_from_slice(b"00000000002");
        tar[156] = b'0';
        tar[345..361].copy_from_slice(b"package/dist/web");
        tar.extend(b"ok");
        tar.resize(2048, 0);
        let gz = |tar: &[u8]| {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(tar).unwrap();
            gz.finish().unwrap()
        };
        assert_eq!(unpack(&gz(&tar)).unwrap(), [("install-button.js".to_owned(), b"ok".to_vec())]);
        // a file cut short, a size that is no number, one far beyond the package
        assert!(unpack(&gz(&tar[..513])).is_err());
        let mut bad = tar.clone();
        bad[124..135].copy_from_slice(b"not a size.");
        assert!(unpack(&gz(&bad)).is_err());
        bad[124..135].copy_from_slice(b"77777777777");
        assert!(unpack(&gz(&bad)).is_err());
    }

    #[test]
    fn serves_only_what_belongs_to_it() {
        let dir = std::env::temp_dir().join(format!("rahmen-inst-{}", rand::random::<u64>()));
        let paths = Paths::new(&dir).unwrap();
        assert!(manifest(&paths, "seeed_e1002").is_none());
        std::fs::create_dir_all(dir.join("firmware")).unwrap();
        let mut full = vec![0xE9u8; 64];
        full.extend(b"..rahmen-fw-build:0.7.0-b300\0..");
        std::fs::write(full_path(&paths, "seeed_e1002"), &full).unwrap();
        let m = manifest(&paths, "seeed_e1002").unwrap();
        assert_eq!(m["version"], "0.7.0-b300");
        assert_eq!(m["builds"][0]["parts"][0]["path"], "/installer/seeed_e1002-full.bin");
        assert_eq!(image(&paths, "seeed_e1002-full.bin").unwrap(), full);
        // a picture address has no firmware, and nothing else in the folder is handed out
        assert!(manifest(&paths, "picture_s6").is_none());
        assert!(image(&paths, "seeed_e1002.bin").is_none());
        assert!(image(&paths, "../rahmen.db-full.bin").is_none());
        let tools = tools_dir(&paths).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(tools.join(ENTRY), b"js").unwrap();
        let version = pin().unwrap().0;
        assert_eq!(tool(&paths, version, ENTRY).unwrap(), b"js");
        assert!(tool(&paths, "0.0.1", ENTRY).is_none());
        assert!(tool(&paths, version, "../../rahmen.db").is_none());
        assert!(tool(&paths, version, "..").is_none());
        // the image for updates over Wi-Fi is not one for a first install
        let mut app = vec![0u8; 32];
        app[0] = 0xE9;
        app.extend([0x32, 0x54, 0xCD, 0xAB]);
        app.extend(b"..rahmen-fw-build:0.7.0-b300\0..");
        std::fs::write(full_path(&paths, "seeed_e1002"), &app).unwrap();
        assert!(manifest(&paths, "seeed_e1002").is_none());
        assert!(image(&paths, "seeed_e1002-full.bin").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
