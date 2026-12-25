//! Updates from the GitHub releases: what the newest version is, and replacing this program
//! with it. Only for the builds the release workflow makes (it sets RAHMEN_ASSET at build time:
//! the name of this build's file in a release); a self-built program is updated by hand.
//!
//! The service runs the program from a folder its user may write to (/opt/rahmen, set up by
//! install.sh), so the server can swap the file itself and then exit; systemd starts the new
//! one (Restart=always).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const REPO: &str = "ultraschuppi/rahmen";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// This build's file in a release, e.g. "rahmen-linux-armv7"; None when built by hand.
pub const ASSET: Option<&str> = option_env!("RAHMEN_ASSET");

#[derive(Clone, Debug, serde::Serialize)]
pub struct Latest {
    pub version: String,
    pub notes: String,
    pub url: String,
    pub published: String,
}

/// "0.2.10" → (0, 2, 10); anything else sorts lowest.
fn parse(v: &str) -> (u32, u32, u32) {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.split(|c: char| !c.is_ascii_digit()).next().unwrap_or("").parse().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn newer(latest: &str, current: &str) -> bool {
    parse(latest) > parse(current)
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let agent: ureq::Agent = ureq::config::Config::builder()
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .http_status_as_error(false)
        .user_agent(concat!("rahmen/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    // most of what is fetched comes from GitHub; the installer's tools come from npm
    let host = url.split("//").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url);
    let host = if host.ends_with("github.com") { "GitHub" } else { host };
    let r = agent.get(url).header("accept", "application/vnd.github+json").call().map_err(|e| anyhow!(tr!("{host} not reachable: {e}", "{host} nicht erreichbar: {e}")))?;
    match r.status().as_u16() {
        200..=299 => Ok(r),
        404 if host == "GitHub" => Err(NotThere(tr!("no version found (is the repository public?)", "keine Version gefunden (ist das Repository öffentlich?)")).into()),
        404 => Err(NotThere(tr!("{host} does not have this file", "{host} hat diese Datei nicht")).into()),
        s => bail!(tr!("{host} answers with HTTP {s}", "{host} antwortet mit HTTP {s}")),
    }
}

/// The address answered 404: what was asked for is not there, the network is fine.
#[derive(Debug)]
pub(crate) struct NotThere(String);
impl std::fmt::Display for NotThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NotThere {}

/// The newest release on GitHub.
pub fn latest() -> Result<Latest> {
    let body = get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?.body_mut().read_to_string()?;
    let v: Value = serde_json::from_str(&body)?;
    Ok(Latest {
        version: v["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_string(),
        notes: v["body"].as_str().unwrap_or_default().to_string(),
        url: v["html_url"].as_str().unwrap_or_default().to_string(),
        published: v["published_at"].as_str().unwrap_or_default().to_string(),
    })
}

pub(crate) fn download(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut r = get(url)?;
    Ok(r.body_mut().with_config().limit(limit).read_to_vec()?)
}

/// Why this program can't replace itself, if it can't.
pub fn cannot_apply() -> Option<String> {
    // the container image sets this: there the image is updated, not the program inside it
    if std::env::var_os("RAHMEN_CONTAINER").is_some() {
        return Some(tr!(
            "rahmen runs in a container: pull the new image (ghcr.io/ultraschuppi/rahmen:latest) and recreate the container.",
            "rahmen läuft in einem Container: das neue Image laden (ghcr.io/ultraschuppi/rahmen:latest) und den Container neu erstellen."
        ));
    }
    if ASSET.is_none() {
        return Some(tr!("This program was built by hand; update it by hand, too.", "Dieses Programm ist selbst gebaut; Updates dann von Hand."));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let probe = dir.join(".rahmen-update-probe");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            None
        }
        Err(_) => {
            let dir = dir.display();
            Some(tr!(
                "The server may not change {dir}. Run the installation once more (see README), then updating works here.",
                "Der Server darf {dir} nicht ändern. Einmal die Installation neu ausführen (siehe README), danach geht das Update hier."
            ))
        }
    }
}

/// Loads `version`'s file for this machine, checks it against the release's SHA256SUMS and puts
/// it in place of the running program. The caller then restarts (exit; systemd starts it again).
pub fn apply(version: &str, data: &Path, db: &crate::db::Db) -> Result<()> {
    if let Some(why) = cannot_apply() {
        bail!(why);
    }
    let asset = ASSET.unwrap();
    let base = format!("https://github.com/{REPO}/releases/download/v{version}");
    let sums = String::from_utf8(download(&format!("{base}/SHA256SUMS"), 64 * 1024)?)?;
    let want = sums
        .lines()
        .find_map(|l| {
            let mut p = l.split_whitespace();
            let (h, n) = (p.next()?, p.next()?);
            (n.trim_start_matches('*') == asset).then(|| h.to_lowercase())
        })
        .ok_or_else(|| anyhow!(tr!("{asset} is missing in version {version}", "{asset} fehlt in Version {version}")))?;
    let bin = download(&format!("{base}/{asset}"), 200 * 1024 * 1024)?;
    let got = Sha256::digest(&bin).iter().map(|b| format!("{b:02x}")).collect::<String>();
    if got != want {
        bail!(tr!("Checksum does not match, update cancelled", "Prüfsumme stimmt nicht, Update abgebrochen"));
    }
    // a copy of the database first, so a bad version can be undone
    backup(data, db).context(tr!("Backup of the database", "Sicherung der Datenbank"))?;
    let exe = std::env::current_exe()?;
    let new = exe.with_file_name(".rahmen.new");
    std::fs::write(&new, &bin)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Some(dir) = exe.parent() {
        own_like(dir, &new);
    }
    // the old one stays as rahmen.old, one step back
    let old = exe.with_file_name("rahmen.old");
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::hard_link(&exe, &old);
    std::fs::rename(&new, &exe)?;
    db.event("info", &trh!("Update from {CURRENT} to {version} installed, restarting", "Update von {CURRENT} auf {version} eingespielt, starte neu"), None);
    Ok(())
}

/// kv: "1" when new versions are installed by themselves at night.
pub const KV_AUTO: &str = "update.auto";
/// kv: the local date of the last nightly look at GitHub, so it happens once a night.
const KV_TRIED: &str = "update.tried";
/// The hour (local time) of the nightly look: frames rarely wake then.
const AUTO_HOUR: u32 = 3;

/// Why updates cannot happen by themselves here, if they cannot. Besides what blocks the button,
/// that needs the systemd service of the install script: after the update the program exits,
/// and only a service manager starts it again (systemd sets INVOCATION_ID for its services).
pub fn auto_blocked() -> Option<String> {
    if let Some(why) = cannot_apply() {
        return Some(why);
    }
    if std::env::var_os("INVOCATION_ID").is_none() {
        return Some(tr!(
            "Automatic updates need rahmen to run as the service the install script sets up; it starts the new version after the update.",
            "Automatische Updates brauchen rahmen als Dienst, wie ihn das Installationsskript einrichtet; der startet nach dem Update die neue Version."
        ));
    }
    None
}

/// Called every minute by the server: once a night around 03:00 local time, when switched on,
/// installs a newer release. Returns true when it did; the caller then exits and systemd starts
/// the new program.
pub fn nightly(db: &crate::db::Db, data: &Path, tz: chrono_tz::Tz) -> bool {
    use chrono::Timelike;
    if db.get_kv(KV_AUTO).as_deref() != Some("1") || auto_blocked().is_some() {
        return false;
    }
    let local = chrono::Utc::now().with_timezone(&tz);
    let today = local.date_naive().to_string();
    if local.hour() != AUTO_HOUR || db.get_kv(KV_TRIED).as_deref() == Some(today.as_str()) {
        return false;
    }
    let _ = db.set_kv(KV_TRIED, &today);
    let l = match latest() {
        Ok(l) => l,
        Err(e) => {
            db.event("warn", &trh!("Automatic update: could not ask GitHub ({e})", "Automatisches Update: GitHub nicht erreichbar ({e})"), None);
            return false;
        }
    };
    if !newer(&l.version, CURRENT) {
        return false;
    }
    let v = &l.version;
    db.event("info", &trh!("Automatic update to {v}", "Automatisches Update auf {v}"), None);
    match apply(&l.version, data, db) {
        Ok(()) => true,
        Err(e) => {
            db.event("error", &trh!("Automatic update to {v} failed: {e:#}", "Automatisches Update auf {v} fehlgeschlagen: {e:#}"), None);
            false
        }
    }
}

/// Gives `path` the owner of `like`. `sudo rahmen update` runs as root, and files it makes would
/// otherwise belong to root, so the service user could not write them the next time (the nightly
/// update failed on a root-owned backup folder). Without root this changes nothing.
fn own_like(like: &Path, path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(like) {
            let _ = std::os::unix::fs::chown(path, Some(m.uid()), Some(m.gid()));
        }
    }
    #[cfg(not(unix))]
    let _ = (like, path);
}

/// rahmen-data/backup/rahmen-<version>.db, the last three kept.
fn backup(data: &Path, db: &crate::db::Db) -> Result<PathBuf> {
    let dir = data.join("backup");
    std::fs::create_dir_all(&dir)?;
    own_like(data, &dir);
    let to = dir.join(format!("rahmen-{CURRENT}.db"));
    let _ = std::fs::remove_file(&to);
    db.conn().execute("VACUUM INTO ?1", [to.to_string_lossy()])?;
    own_like(data, &to);
    let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "db")).collect();
    all.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    while all.len() > 3 {
        let _ = std::fs::remove_file(all.remove(0));
    }
    Ok(to)
}

/// `rahmen update` on the command line: same as the button, then restarts the service.
pub fn cli(data: &Path, db: &crate::db::Db) -> Result<()> {
    println!("{}", trh!("Installed: {CURRENT}", "Installiert: {CURRENT}"));
    let l = latest()?;
    if !newer(&l.version, CURRENT) {
        println!("{}", trh!("This is the newest version.", "Das ist die neueste Version."));
        return Ok(());
    }
    let v = &l.version;
    println!("{}", trh!("New: {v} – loading …", "Neu: {v} – wird geladen …"));
    apply(&l.version, data, db)?;
    let restarted = std::process::Command::new("systemctl").args(["restart", "rahmen"]).status().is_ok_and(|s| s.success());
    println!(
        "{}",
        if restarted {
            trh!("Done, the service runs the new version.", "Fertig, der Dienst läuft mit der neuen Version.")
        } else {
            trh!("Done. Now restart rahmen.", "Fertig. Jetzt rahmen neu starten.")
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert!(super::newer("0.2.0", "0.1.0"));
        assert!(super::newer("v0.10.0", "0.9.3"));
        assert!(!super::newer("0.2.0", "0.2.0"));
        assert!(!super::newer("0.1.9", "0.2.0"));
    }
}
