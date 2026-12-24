//! What the device remembers across sleep and power loss (NVS flash storage): the Wi-Fi to
//! join, the server to ask, and the fingerprint of the picture on the panel.

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};

// Development defaults from `local.cfg`, see `build.rs`; empty in a release build. Used until
// the setup stored others.
const DEFAULT_WIFI_SSID: &str = env!("RAHMEN_FW_WIFI_SSID");
const DEFAULT_WIFI_PASSWORD: &str = env!("RAHMEN_FW_WIFI_PASSWORD");
const DEFAULT_SERVER_URL: &str = env!("RAHMEN_FW_SERVER_URL");

const NAMESPACE: &str = "rahmen";
/// Where the firmware kept its settings while it was a project of its own.
const OLD_NAMESPACE: &str = "tafel";
const KEYS: [&str; 8] = [KEY_SSID, KEY_PASSWORD, KEY_SERVER, KEY_ETAG, KEY_FRESH, KEY_TRIED_FIRMWARE, KEY_TOKEN, KEY_WAITS];
const KEY_SSID: &str = "ssid";
const KEY_PASSWORD: &str = "pass";
const KEY_SERVER: &str = "server";
const KEY_ETAG: &str = "etag";
const KEY_FRESH: &str = "fresh";
/// How often a build is downloaded before the panel leaves it alone.
const FIRMWARE_TRIES: u32 = 3;
const KEY_TRIED_FIRMWARE: &str = "fwtried";
const KEY_TOKEN: &str = "token";
const KEY_WAITS: &str = "waits";

/// Longest values the Wi-Fi driver takes; the server address is our own limit.
pub const MAX_SSID: usize = 32;
pub const MAX_PASSWORD: usize = 64;
pub const MAX_SERVER: usize = 120;

#[derive(Clone, Default)]
pub struct Settings {
    pub ssid: String,
    pub password: String,
    /// Without trailing slash, e.g. `http://192.168.1.10:8765`. Empty: the panel looks for
    /// the server on the network (`find.rs`) and keeps what it found.
    pub server: String,
}

impl Settings {
    pub fn is_complete(&self) -> bool {
        !self.ssid.is_empty()
    }
}

pub struct Store {
    nvs: EspNvs<NvsDefault>,
}

impl Store {
    pub fn new(partition: EspDefaultNvsPartition) -> Result<Self> {
        let store = Store { nvs: EspNvs::new(partition.clone(), NAMESPACE, true)? };
        // A panel that ran the firmware under its old name keeps its Wi-Fi, server and token.
        if store.get(KEY_SSID).is_none() {
            if let Ok(old) = EspNvs::new(partition, OLD_NAMESPACE, false) {
                let mut buf = [0u8; 160];
                for key in KEYS {
                    if let Ok(Some(value)) = old.get_str(key, &mut buf) {
                        store.nvs.set_str(key, value)?;
                    }
                }
            }
        }
        Ok(store)
    }

    fn get(&self, key: &str) -> Option<String> {
        let mut buf = [0u8; 160];
        self.nvs.get_str(key, &mut buf).ok().flatten().map(str::to_owned)
    }

    /// Stored settings, or the development defaults when the setup page was never used.
    pub fn settings(&self) -> Settings {
        match self.get(KEY_SSID) {
            Some(ssid) => Settings {
                ssid,
                password: self.get(KEY_PASSWORD).unwrap_or_default(),
                server: self.get(KEY_SERVER).unwrap_or_default(),
            },
            None => Settings {
                ssid: DEFAULT_WIFI_SSID.into(),
                password: DEFAULT_WIFI_PASSWORD.into(),
                server: DEFAULT_SERVER_URL.into(),
            },
        }
    }

    pub fn save(&self, s: &Settings) -> Result<()> {
        self.nvs.set_str(KEY_SSID, &s.ssid)?;
        self.nvs.set_str(KEY_PASSWORD, &s.password)?;
        self.nvs.set_str(KEY_SERVER, &s.server)?;
        // The panel shows the setup instructions now: the next picture must be painted even if
        // it is the one from before. And nobody has seen these settings work yet.
        self.nvs.set_str(KEY_ETAG, "")?;
        self.nvs.set_str(KEY_FRESH, "1")?;
        // The token stays for now: the server hands it out only once. The next start keeps it
        // only if that server proves to be here (`fetch_and_show`), and sends it nowhere else.
        self.nvs.set_str(KEY_WAITS, "")?;
        Ok(())
    }

    /// The server moved or was found on the network; the panel's token stays.
    pub fn set_server(&self, server: &str) -> Result<()> {
        self.nvs.set_str(KEY_SERVER, server)?;
        Ok(())
    }

    /// What the server gave this panel to identify itself; empty until it was connected there.
    pub fn token(&self) -> String {
        self.get(KEY_TOKEN).unwrap_or_default()
    }

    /// Also forgets the picture: whatever the panel shows now, the next one must be painted.
    pub fn set_token(&self, token: &str) -> Result<()> {
        self.nvs.set_str(KEY_TOKEN, token)?;
        self.nvs.set_str(KEY_ETAG, "")?;
        self.nvs.set_str(KEY_WAITS, "")?;
        Ok(())
    }

    /// How often in a row the server said that nobody has connected this panel yet.
    pub fn waits(&self) -> u32 {
        self.get(KEY_WAITS).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    pub fn set_waits(&self, n: u32) -> Result<()> {
        self.nvs.set_str(KEY_WAITS, &n.to_string())?;
        Ok(())
    }

    /// True from saving on the setup page until the first picture arrived with those settings.
    pub fn fresh(&self) -> bool {
        self.get(KEY_FRESH).is_some_and(|v| !v.is_empty())
    }

    pub fn confirm(&self) -> Result<()> {
        if self.fresh() {
            self.nvs.set_str(KEY_FRESH, "")?;
        }
        Ok(())
    }

    /// Whether to try installing this build: not when it was installed before (and did not
    /// stay), and not after [`FIRMWARE_TRIES`] downloads of it failed. Stored as the build's
    /// name once it was installed, or as name, space and the number of failed tries.
    pub fn may_try_firmware(&self, build: &str) -> bool {
        self.firmware_tries(build).is_some_and(|n| n < FIRMWARE_TRIES)
    }

    /// Failed tries for this build so far; `None` once it was installed.
    fn firmware_tries(&self, build: &str) -> Option<u32> {
        let stored = self.get(KEY_TRIED_FIRMWARE).unwrap_or_default();
        if stored == build {
            return None;
        }
        Some(stored.strip_prefix(build).and_then(|r| r.strip_prefix(' ')).and_then(|n| n.parse().ok()).unwrap_or(0))
    }

    /// Counts a try before it starts, so one that ends in a crash counts too.
    pub fn count_firmware_try(&self, build: &str) -> Result<()> {
        let n = self.firmware_tries(build).unwrap_or(FIRMWARE_TRIES);
        self.nvs.set_str(KEY_TRIED_FIRMWARE, &format!("{build} {}", n + 1))?;
        Ok(())
    }

    /// The build was written and is started next: never install it a second time.
    pub fn set_tried_firmware(&self, build: &str) -> Result<()> {
        self.nvs.set_str(KEY_TRIED_FIRMWARE, build)?;
        Ok(())
    }

    /// Fingerprint of the picture the panel shows; empty when unknown.
    pub fn etag(&self) -> String {
        self.get(KEY_ETAG).unwrap_or_default()
    }

    pub fn set_etag(&self, etag: &str) -> Result<()> {
        self.nvs.set_str(KEY_ETAG, etag)?;
        Ok(())
    }
}
