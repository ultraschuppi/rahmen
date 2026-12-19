//! Settings, stored as JSON in the database and edited in the web UI.
//! Every group has defaults, so a fresh install works and new fields need no migration.

use serde::{Deserialize, Serialize};

/// The six Spectra 6 inks in palette order: black, white, yellow, red, blue, green.
/// What the panel is sent: pure colours in an indexed PNG.
pub const PURE: [[u8; 3]; 6] = [
    [0, 0, 0],
    [255, 255, 255],
    [255, 255, 0],
    [255, 0, 0],
    [0, 0, 255],
    [0, 255, 0],
];
/// What the inks really look like (darker, more muted). Dithering is done against these.
/// A starting point from community measurements of Spectra 6 panels.
pub const MEASURED: [[u8; 3]; 6] = [
    [25, 30, 33],
    [232, 232, 232],
    [239, 222, 68],
    [178, 19, 24],
    [33, 87, 186],
    [18, 95, 32],
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Slot {
    /// "HH:MM", local time.
    pub time: String,
    /// Show the info tiles (weather, calendar) on this slot's picture.
    pub info: bool,
}

impl Default for Slot {
    fn default() -> Self {
        Slot { time: "07:00".into(), info: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Vacation {
    pub from: String, // YYYY-MM-DD
    pub to: String,   // YYYY-MM-DD, inclusive
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Schedule {
    pub timezone: String,
    pub weekday: Vec<Slot>,
    pub weekend: Vec<Slot>,
    /// Public holidays use the weekend plan.
    pub holidays_as_weekend: bool,
    /// German state for the holidays, e.g. "BY", "NW". Empty: only nationwide ones.
    pub state: String,
    /// Days in a vacation use the weekend plan.
    pub vacations: Vec<Vacation>,
    /// A panel that checks in this many minutes before a slot gets that slot's picture
    /// (it wakes a little early on purpose, and its clock drifts).
    pub early_minutes: i64,
    pub paused: bool,
}

impl Default for Schedule {
    fn default() -> Self {
        Schedule {
            timezone: "Europe/Berlin".into(),
            weekday: vec![
                Slot { time: "06:30".into(), info: true },
                Slot { time: "12:00".into(), info: false },
            ],
            weekend: vec![
                Slot { time: "08:30".into(), info: true },
                Slot { time: "13:00".into(), info: false },
            ],
            holidays_as_weekend: true,
            state: "BY".into(),
            vacations: vec![],
            early_minutes: 20,
            paused: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Display {
    /// landscape | landscape_flipped | portrait_ccw | portrait_cw
    pub mount: String,
    /// Share of a photo that may be cut away before "auto" shows it whole instead.
    pub auto_crop_limit: f32,
    /// Around a photo shown whole: "white" | "black".
    pub background: String,
    /// Send the test pattern instead of photos (to check the mount).
    pub test_pattern: bool,
    /// Information next to the photo: auto | none | band | column | thirds (landscape panels only).
    pub info_layout: String,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            mount: "portrait_ccw".into(),
            auto_crop_limit: 0.35,
            background: "white".into(),
            test_pattern: false,
            info_layout: "auto".into(),
        }
    }
}

impl Display {
    pub fn portrait(&self) -> bool {
        self.mount.starts_with("portrait")
    }
    pub fn logical_size(&self) -> (u32, u32) {
        if self.portrait() { (1440, 2560) } else { (2560, 1440) }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tone {
    pub autocontrast: bool,
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// 0 = off, 1 = strong
    pub scurve: f32,
    /// 0 = off
    pub sharpen: f32,
    /// floyd | none
    pub dither: String,
    pub measured: [[u8; 3]; 6],
}

impl Default for Tone {
    fn default() -> Self {
        Tone {
            autocontrast: true,
            exposure: 1.05,
            contrast: 1.10,
            saturation: 1.45,
            scurve: 0.25,
            sharpen: 0.6,
            dither: "floyd".into(),
            measured: MEASURED,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Selection {
    pub favorite_weight: f64,
    /// Don't repeat any of the last N shown, N = share × pool size.
    pub avoid_recent_share: f64,
    /// Don't follow a photo with one taken the same day.
    pub avoid_same_day: bool,
}

impl Default for Selection {
    fn default() -> Self {
        Selection { favorite_weight: 3.0, avoid_recent_share: 0.5, avoid_same_day: true }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub schedule: Schedule,
    pub display: Display,
    pub tone: Tone,
    pub selection: Selection,
}

impl Settings {
    /// Changes whenever a setting that affects the rendered picture changes
    /// (not the test-pattern switch: the test pattern has its own render key).
    pub fn render_hash(&self) -> String {
        let d = &self.display;
        let key = serde_json::to_string(&(&d.mount, d.auto_crop_limit, &d.background, &self.tone, 1)).unwrap_or_default();
        sha1_smol::Sha1::from(key).digest().to_string()[..10].to_string()
    }
}

pub const MOUNTS: [(&str, &str); 4] = [
    ("portrait_ccw", "Hochkant (nach links gedreht)"),
    ("portrait_cw", "Hochkant (nach rechts gedreht)"),
    ("landscape", "Quer"),
    ("landscape_flipped", "Quer, auf dem Kopf"),
];

pub const STATES: [(&str, &str); 16] = [
    ("BW", "Baden-Württemberg"),
    ("BY", "Bayern"),
    ("BE", "Berlin"),
    ("BB", "Brandenburg"),
    ("HB", "Bremen"),
    ("HH", "Hamburg"),
    ("HE", "Hessen"),
    ("MV", "Mecklenburg-Vorpommern"),
    ("NI", "Niedersachsen"),
    ("NW", "Nordrhein-Westfalen"),
    ("RP", "Rheinland-Pfalz"),
    ("SL", "Saarland"),
    ("SN", "Sachsen"),
    ("ST", "Sachsen-Anhalt"),
    ("SH", "Schleswig-Holstein"),
    ("TH", "Thüringen"),
];
