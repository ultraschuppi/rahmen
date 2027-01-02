//! Settings, stored as JSON in the database and edited in the web UI.
//! Every group has defaults, so a fresh install works and new fields need no migration.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

/// Bump when photos are prepared or dithered differently: part of every picture's key.
const PHOTO_VERSION: u32 = 2;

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
    /// Country of the public and school holidays (ISO code, "DE").
    pub country: String,
    /// Its region as OpenHolidays names it ("DE-BY", "AT-TI", "DE-BY-AU"). Empty: only
    /// nationwide holidays. Older settings hold the German state alone ("BY").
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
                Slot { time: "20:00".into(), info: true },
            ],
            weekend: vec![
                Slot { time: "08:30".into(), info: true },
                Slot { time: "13:00".into(), info: false },
                Slot { time: "20:00".into(), info: true },
            ],
            holidays_as_weekend: true,
            country: "DE".into(),
            state: "DE-BY".into(),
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
    /// The column's tiles in order (#68); empty: its own four (weather, timetable, homework,
    /// calendar), all kept.
    pub column: Vec<ColumnTile>,
}

/// A tile in the large frame's column: its key, and whether it stays when space runs out.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ColumnTile {
    pub key: String,
    #[serde(default)]
    pub keep: bool,
}

impl Default for Display {
    fn default() -> Self {
        Display {
            mount: "portrait_ccw".into(),
            auto_crop_limit: 0.35,
            background: "white".into(),
            test_pattern: false,
            info_layout: "auto".into(),
            column: vec![],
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
    /// How much of a colour cast is taken out before the rest: 0 = off, 1 = all of it.
    pub white_balance: f32,
    pub saturation: f32,
    /// 0 = off, 1 = strong
    pub scurve: f32,
    /// 0 = off
    pub sharpen: f32,
    /// floyd | none
    pub dither: String,
    pub measured: [[u8; 3]; 6],
}

impl Tone {
    /// The ink colours to dither against on a panel with these inks: the household's calibration
    /// is for Spectra 6; other sets bring their own. The curve (contrast, exposure …) applies to all.
    pub fn measured_for(&self, inks: &crate::inks::InkSet) -> &[[u8; 3]] {
        if inks.key == crate::inks::SPECTRA6.key { &self.measured } else { inks.measured }
    }
}

impl Default for Tone {
    fn default() -> Self {
        Tone {
            autocontrast: true,
            exposure: 1.05,
            contrast: 1.10,
            white_balance: 0.7,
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

impl Settings {
    /// The schedule's old vacation list became the holidays under Infos (with "weekend" on):
    /// one list instead of two. Runs on every load; a save then stores the moved entries.
    pub fn migrate(&mut self) {
        // GitHub came in as `info.github` before the sources had a place of their own. A page
        // loaded before the update still sends it there: a token typed into it wins.
        if let Some(g) = self.info.old_github.take() {
            let typed = g.get("token").and_then(serde_json::Value::as_str).is_some_and(|t| !t.trim().is_empty() && t != PASSWORD_MASK);
            if typed || !self.sources.contains_key("github") {
                self.sources.insert("github".into(), g);
            }
        }
        for v in std::mem::take(&mut self.schedule.vacations) {
            self.info.trips.push(Trip { name: v.name, from: v.from, to: v.to, ..Default::default() });
        }
        // the German state alone ("BY") became the region with its country ("DE-BY")
        let sc = &mut self.schedule;
        if sc.country.trim().is_empty() {
            sc.country = "DE".into();
        }
        if !sc.state.is_empty() && !sc.state.contains('-') {
            sc.state = format!("{}-{}", sc.country.trim().to_uppercase(), sc.state.trim());
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Language of the picture and the log: "en" or "de"; "" until the first browser sets it.
    pub language: String,
    pub schedule: Schedule,
    pub display: Display,
    pub tone: Tone,
    pub selection: Selection,
    pub info: Info,
    /// The sources that describe themselves (`sources::registry`), by id.
    pub sources: std::collections::BTreeMap<String, serde_json::Value>,
}

impl Settings {
    /// Reads the stored text. What cannot be read goes back to its default, field by field
    /// (`tone.contrast`), and is named; everything else stays.
    pub fn read(text: &str) -> (Settings, Vec<String>) {
        if let Ok(s) = serde_json::from_str(text) {
            return (s, vec![]);
        }
        let Ok(Value::Object(all)) = serde_json::from_str(text) else {
            return (Settings::default(), vec!["settings".into()]);
        };
        let reads = |v: Value| serde_json::from_value::<Settings>(v).is_ok();
        let (mut good, mut lost) = (Map::new(), vec![]);
        for (section, part) in all {
            if let Value::Object(fields) = part {
                let mut kept = Map::new();
                for (k, v) in fields {
                    if reads(json!({ &section: { &k: &v } })) {
                        kept.insert(k, v);
                    } else {
                        lost.push(format!("{section}.{k}"));
                    }
                }
                good.insert(section, Value::Object(kept));
            } else if reads(json!({ &section: &part })) {
                good.insert(section, part);
            } else {
                lost.push(section);
            }
        }
        match serde_json::from_value(Value::Object(good)) {
            Ok(s) => (s, lost),
            Err(_) => (Settings::default(), vec!["settings".into()]),
        }
    }

    /// The text to store, or the fields that could not be read back from it: a number too
    /// large for its field is infinite here, and JSON has no such number.
    pub fn to_text(&self) -> Result<String, Vec<String>> {
        let text = serde_json::to_string(self).map_err(|e| vec![e.to_string()])?;
        match Settings::read(&text).1 {
            lost if lost.is_empty() => Ok(text),
            lost => Err(lost),
        }
    }

    /// Changes whenever a setting that affects the rendered picture changes
    /// (not the test-pattern switch: the test pattern has its own render key).
    pub fn render_hash(&self) -> String {
        let d = &self.display;
        let key = serde_json::to_string(&(&d.mount, d.auto_crop_limit, &d.background, &self.tone, PHOTO_VERSION, &self.language)).unwrap_or_default();
        sha1_smol::Sha1::from(key).digest().to_string()[..10].to_string()
    }
}

pub const MOUNTS: [&str; 4] = ["portrait_ccw", "portrait_cw", "landscape", "landscape_flipped"];

/// The mounts with their names in the request's language, in the order of `MOUNTS`.
pub fn mounts() -> Vec<(&'static str, String)> {
    vec![
        ("portrait_ccw", tr!("Portrait (rotated left)", "Hochkant (nach links gedreht)")),
        ("portrait_cw", tr!("Portrait (rotated right)", "Hochkant (nach rechts gedreht)")),
        ("landscape", tr!("Landscape", "Quer")),
        ("landscape_flipped", tr!("Landscape, upside down", "Quer, auf dem Kopf")),
    ]
}

/// The German states (for the public holidays) with their names in the request's language.
pub fn states() -> Vec<(&'static str, String)> {
    vec![
        ("BW", tr!("Baden-Württemberg", "Baden-Württemberg")),
        ("BY", tr!("Bavaria", "Bayern")),
        ("BE", tr!("Berlin", "Berlin")),
        ("BB", tr!("Brandenburg", "Brandenburg")),
        ("HB", tr!("Bremen", "Bremen")),
        ("HH", tr!("Hamburg", "Hamburg")),
        ("HE", tr!("Hesse", "Hessen")),
        ("MV", tr!("Mecklenburg-Western Pomerania", "Mecklenburg-Vorpommern")),
        ("NI", tr!("Lower Saxony", "Niedersachsen")),
        ("NW", tr!("North Rhine-Westphalia", "Nordrhein-Westfalen")),
        ("RP", tr!("Rhineland-Palatinate", "Rheinland-Pfalz")),
        ("SL", tr!("Saarland", "Saarland")),
        ("SN", tr!("Saxony", "Sachsen")),
        ("ST", tr!("Saxony-Anhalt", "Sachsen-Anhalt")),
        ("SH", tr!("Schleswig-Holstein", "Schleswig-Holstein")),
        ("TH", tr!("Thuringia", "Thüringen")),
    ]
}

// -- information sources ------------------------------------------------------------

/// Shown in place of a stored password; a saved value equal to it keeps the old one.
pub const PASSWORD_MASK: &str = "••••••••";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WeatherCfg {
    /// Place name as picked in the web app (display only).
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    /// "dwd" for the German weather service's ICON models, "" for Open-Meteo's own choice.
    pub model: String,
    /// A second place, optional: where the holiday goes, shown in one line under the home weather.
    pub place2: String,
    pub lat2: f64,
    pub lon2: f64,
}

impl Default for WeatherCfg {
    fn default() -> Self {
        WeatherCfg { place: String::new(), lat: 0.0, lon: 0.0, model: "dwd".into(), place2: String::new(), lat2: 0.0, lon2: 0.0 }
    }
}

impl WeatherCfg {
    pub fn configured(&self) -> bool {
        self.lat != 0.0 || self.lon != 0.0
    }
    pub fn configured2(&self) -> bool {
        self.configured() && (self.lat2 != 0.0 || self.lon2 != 0.0)
    }
}

/// One iCal feed, e.g. a Google calendar's private iCal address.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Calendar {
    pub name: String,
    pub url: String,
    /// Its multi-day entries (a business trip, a class trip) go to the tile "Die nächsten Tage".
    pub multiday: bool,
    /// A waste collection calendar (its pickups go to the weather tile): `None` = recognized
    /// by its name, address or entries, as calendars saved before this field were.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waste: Option<bool>,
    /// Only between the server and the web app, never stored: which stored link a masked
    /// `url` ("calendar.google.com/••••") stands for (`sources::cal_key` of it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub key: String,
}

impl Default for Calendar {
    fn default() -> Self {
        Calendar { name: String::new(), url: String::new(), multiday: true, waste: None, key: String::new() }
    }
}

impl Calendar {
    /// The stored link a calendar from the web app stands for: the one with its `key`, when
    /// the web app sent back its mask unchanged. None when `url` is no mask; an empty link for
    /// a mask that stands for nothing stored.
    pub fn stored_link(&self, stored: &[Calendar]) -> Option<String> {
        let sent = self.url.trim();
        let is_mask = sent.strip_suffix(PASSWORD_MASK).and_then(|h| h.strip_suffix('/')).is_some_and(|h| !h.is_empty() && !h.contains('/'));
        if !is_mask {
            return None;
        }
        let old = stored.iter().find(|o| !self.key.is_empty() && crate::sources::cal_key(&o.url) == self.key && crate::sources::registry::link_mask(o.url.trim()) == sent);
        Some(old.map(|o| o.url.clone()).unwrap_or_default())
    }
}

/// One child's WebUntis login.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct UntisKid {
    pub name: String,
    /// e.g. "neilo.webuntis.com" (the host of the school's WebUntis address)
    pub server: String,
    /// The school's login name as WebUntis shows it, e.g. "gym-musterstadt"
    pub school: String,
    pub user: String,
    pub password: String,
    /// Whose timetable: 0 = the login's own (student), 1 = class, 5 = a student by id.
    pub element_type: i64,
    pub element_id: i64,
}

impl UntisKid {
    pub fn configured(&self) -> bool {
        (!self.server.is_empty() || !self.school.is_empty()) && !self.user.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Untis {
    /// "HH:MM" local: the day's first fetch (the school has its changes in by then).
    pub fetch_time: String,
    pub kids: Vec<UntisKid>,
}

impl Default for Untis {
    fn default() -> Self {
        Untis { fetch_time: "06:00".into(), kids: vec![] }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Info {
    pub weather: WeatherCfg,
    pub calendars: Vec<Calendar>,
    pub untis: Untis,
    /// Ski resorts whose bergfex snow report goes into the weather tile, one line each.
    #[serde(default)]
    pub ski: Vec<SkiResort>,
    /// Holidays planned ahead: the next one is shown with a countdown, its weather and snow.
    #[serde(default)]
    pub trips: Vec<Trip>,
    /// A countdown to the next school holidays of the schedule's region, under the trips.
    #[serde(default)]
    pub school_holidays: bool,
    /// Where GitHub's settings were before `Settings::sources` (only read, for `migrate`).
    #[serde(default, rename = "github", skip_serializing)]
    pub old_github: Option<serde_json::Value>,
}

/// A holiday planned ahead: where, when, and which ski resorts belong to it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Trip {
    /// "Skiurlaub Sölden"; empty: the place's name.
    pub name: String,
    /// YYYY-MM-DD
    pub from: String,
    /// YYYY-MM-DD, inclusive
    pub to: String,
    /// Place as picked in the web app (for the weather), optional.
    pub place: String,
    pub lat: f64,
    pub lon: f64,
    pub ski: Vec<SkiResort>,
    /// Its days use the weekend plan (the schedule's slots, the programme's badge).
    pub weekend: bool,
    /// Things to do before it ("buy ski passes" a week before), shown in the tile when due.
    pub reminders: Vec<Reminder>,
}

impl Default for Trip {
    fn default() -> Self {
        Trip { name: String::new(), from: String::new(), to: String::new(), place: String::new(), lat: 0.0, lon: 0.0, ski: vec![], weekend: true, reminders: vec![] }
    }
}

/// A thing to do before a holiday: shown from `days` before its first day until that day,
/// unless ticked off in the web app.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Reminder {
    pub text: String,
    /// Days before the first day from which it shows.
    pub days: i64,
    pub done: bool,
}

impl Trip {
    /// Whether `d` (YYYY-MM-DD) lies within it.
    pub fn covers(&self, d: chrono::NaiveDate) -> bool {
        self.dates().is_some_and(|(f, t)| f <= d && d <= t)
    }
    pub fn located(&self) -> bool {
        self.lat != 0.0 || self.lon != 0.0
    }
    /// First and last day; a missing or earlier end means a single day.
    pub fn dates(&self) -> Option<(chrono::NaiveDate, chrono::NaiveDate)> {
        let f = chrono::NaiveDate::parse_from_str(&self.from, "%Y-%m-%d").ok()?;
        let t = chrono::NaiveDate::parse_from_str(&self.to, "%Y-%m-%d").ok().filter(|t| *t >= f).unwrap_or(f);
        Some((f, t))
    }
    /// The reminders due on `date`: from their day on until the first day, not ticked off.
    pub fn due_reminders(&self, date: chrono::NaiveDate) -> Vec<String> {
        let Some((from, _)) = self.dates() else { return vec![] };
        self.reminders
            .iter()
            .filter(|r| !r.done && !r.text.trim().is_empty())
            // clamped: a huge number typed in would overflow the date arithmetic
            .filter(|r| from - chrono::Duration::days(r.days.clamp(0, 365)) <= date && date <= from)
            .map(|r| r.text.trim().to_string())
            .collect()
    }
    /// What the tile calls it: the name, else the place without its region.
    pub fn title(&self) -> String {
        let n = self.name.trim();
        if !n.is_empty() {
            return n.to_string();
        }
        let p = self.place.split(',').next().unwrap_or("").trim();
        // the picture's word, so in the household's language
        if p.is_empty() { trh!("Holiday", "Urlaub") } else { p.to_string() }
    }
}

/// A ski resort picked from bergfex's index in the web app.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SkiResort {
    pub name: String,
    /// "https://www.bergfex.at/soelden/schneebericht/"
    pub url: String,
}

impl SkiResort {
    /// The name as the tile shows it: "Stuhleck - Spital am Semmering" → "Stuhleck".
    pub fn short(&self) -> String {
        self.name.split(" - ").next().unwrap_or("").split(" / ").next().unwrap_or("").trim().to_string()
    }
}

impl Info {
    /// Any source set up at all? Without one the pictures show the placeholder day.
    pub fn any_configured(&self) -> bool {
        self.weather.configured() || self.calendars.iter().any(|c| !c.url.is_empty()) || self.untis.kids.iter().any(|k| k.configured()) || !self.trips.is_empty()
    }
    /// The trip under way on `date`, else the next one to come.
    pub fn next_trip(&self, date: chrono::NaiveDate) -> Option<&Trip> {
        self.trips
            .iter()
            .filter_map(|t| t.dates().map(|d| (d, t)))
            .filter(|((_, to), _)| *to >= date)
            .min_by_key(|((from, _), _)| *from)
            .map(|(_, t)| t)
    }
    /// A copy for the web app: passwords replaced by the mask, calendar links by their host
    /// and the mask (a secret address is a password).
    pub fn masked(&self) -> Info {
        let mut i = self.clone();
        for c in i.calendars.iter_mut().filter(|c| !c.url.trim().is_empty()) {
            c.key = crate::sources::cal_key(&c.url);
            c.url = crate::sources::registry::link_mask(c.url.trim());
        }
        for k in &mut i.untis.kids {
            if !k.password.is_empty() {
                k.password = PASSWORD_MASK.into();
            }
        }
        i
    }
    /// Takes the stored calendar links back where the web app sent their mask. Refuses the
    /// whole save rather than lose a calendar: a mask that stands for nothing stored (another
    /// page changed the calendars meanwhile), a link with a mask's dots in it (pasted into the
    /// mask), and anything that is no web address, as far as it is new: a link stored already
    /// (an operation, a page from before the masks send them in full) passes as it is. A full
    /// link beside the mask of the same one is dropped: the waste search may add one that is
    /// stored, which the page cannot see.
    pub fn take_calendar_links(&mut self, stored: &Info) -> Result<(), String> {
        // per calendar: 0 = came as a mask, 1 = in full and stored already, 2 = new
        let mut came = vec![];
        for c in &mut self.calendars {
            let sent = c.url.trim().to_string();
            let link = c.stored_link(&stored.calendars);
            // a full link that is stored already is not new (an operation, a page from before
            // the masks): it is neither checked nor dropped as a duplicate
            let known = link.is_none() && !sent.is_empty() && stored.calendars.iter().any(|o| o.url.trim() == sent);
            came.push(if link.is_some() { 0 } else if known { 1 } else { 2 });
            match link {
                None if known => c.url = sent,
                Some(url) if url.is_empty() => {
                    return Err(tr!(
                        "The calendars were changed elsewhere in the meantime. Reload the page and save again.",
                        "Die Kalender wurden inzwischen anderswo geändert. Bitte die Seite neu laden und noch einmal speichern."
                    ))
                }
                Some(url) => c.url = url,
                None => {
                    let name = c.name.trim();
                    if sent.contains(PASSWORD_MASK) {
                        return Err(tr!(
                            "Calendar “{name}”: the new link landed inside the stored one. Clear the field, then paste the link.",
                            "Kalender „{name}“: Der neue Link ist in den gespeicherten geraten. Das Feld leeren, dann den Link einfügen."
                        ));
                    }
                    let lower = sent.to_ascii_lowercase();
                    if !sent.is_empty() && !["https://", "http://", "webcal://"].iter().any(|p| lower.starts_with(p)) {
                        return Err(tr!("Calendar “{name}”: the link must start with https://.", "Kalender „{name}“: Der Link muss mit https:// beginnen."));
                    }
                    c.url = sent;
                }
            }
            c.key.clear();
        }
        let links: Vec<String> = self.calendars.iter().map(|c| c.url.clone()).collect();
        let mut i = 0;
        self.calendars.retain(|c| {
            let me = i;
            i += 1;
            let same = |j: usize| j != me && links[j] == c.url;
            let dup = match came[me] {
                0 => false,
                // the waste search re-adding a stored link, which the page sees only as a mask
                1 => (0..links.len()).any(|j| same(j) && came[j] == 0),
                // a new one: once, and not again beside one that is stored
                _ => (0..links.len()).any(|j| same(j) && (came[j] != 2 || j < me)),
            };
            c.url.is_empty() || !dup
        });
        Ok(())
    }

    /// Takes the stored passwords back where the web app sent the mask.
    pub fn unmask(&mut self, stored: &Info) {
        for k in &mut self.untis.kids {
            if k.password == PASSWORD_MASK {
                // same user and school; else the same user alone (the school may have been retyped).
                // Always the same server: a stored password is never sent anywhere else.
                let server = |o: &&UntisKid| o.server.trim().eq_ignore_ascii_case(k.server.trim());
                let same = |o: &&UntisKid| server(o) && o.user == k.user.trim() && o.school == k.school.trim();
                let user_only = |o: &&UntisKid| server(o) && o.user == k.user.trim();
                k.password = stored
                    .untis
                    .kids
                    .iter()
                    .find(same)
                    .or_else(|| stored.untis.kids.iter().find(user_only))
                    .map(|o| o.password.clone())
                    .unwrap_or_default();
            }
        }
    }
}

#[cfg(test)]
mod stored_passwords {
    use super::*;

    /// GitHub's settings moved from `info.github` to `sources.github`; what was saved stays.
    #[test]
    fn github_moves_to_the_sources() {
        let mut s: Settings = serde_json::from_value(serde_json::json!({ "info": { "github": { "token": "sesame", "repos": ["a/b"] } } })).unwrap();
        s.migrate();
        assert_eq!(s.sources["github"], serde_json::json!({ "token": "sesame", "repos": ["a/b"] }));
        let saved = serde_json::to_value(&s).unwrap();
        assert!(saved["info"].get("github").is_none());
    }


    #[test]
    fn stay_with_the_server_they_were_entered_for() {
        let kid = |server: &str, school: &str, password: &str| UntisKid { server: server.into(), school: school.into(), user: "kid".into(), password: password.into(), ..Default::default() };
        let mut stored = Info::default();
        stored.untis.kids = vec![kid("neilo.webuntis.com", "gym", "secret")];
        let sent = |server: &str, school: &str| {
            let mut i = Info::default();
            i.untis.kids = vec![kid(server, school, PASSWORD_MASK)];
            i.unmask(&stored);
            i.untis.kids[0].password.clone()
        };
        assert_eq!(sent("neilo.webuntis.com", "gym"), "secret");
        assert_eq!(sent("Neilo.WebUntis.com ", "gym retyped"), "secret");
        // another server never gets it, whatever else matches
        assert_eq!(sent("attacker.example", "gym"), "");
        assert_eq!(sent("", "gym"), "");
    }

    /// Calendar links go to the web app as host and mask, and come back as stored: each by its
    /// own key, also when another calendar on the same host was removed before it.
    #[test]
    fn calendar_links_are_masked_and_kept() {
        let cal = |name: &str, url: &str| Calendar { name: name.into(), url: url.into(), ..Default::default() };
        let mut stored = Info::default();
        stored.calendars = vec![cal("Mum", "https://calendar.google.com/calendar/ical/a/private-1/basic.ics"), cal("Dad", "https://calendar.google.com/calendar/ical/b/private-2/basic.ics"), cal("Bins", "https://u:pw@cloud.example.org/x.ics")];
        let shown = stored.masked();
        let text = serde_json::to_string(&shown).unwrap();
        assert!(!text.contains("private-") && !text.contains("pw@") && !text.contains("/x.ics"), "{text}");
        assert_eq!(shown.calendars[0].url, format!("calendar.google.com/{PASSWORD_MASK}"));
        assert_eq!(shown.calendars[2].url, format!("cloud.example.org/{PASSWORD_MASK}"));
        // sent back as shown, Mum removed and Dad renamed: Dad keeps his own link
        let mut sent: Info = serde_json::from_str(&text).unwrap();
        sent.calendars.remove(0);
        sent.calendars[0].name = "Papa".into();
        sent.calendars.push(cal("New", "https://example.net/new.ics"));
        sent.take_calendar_links(&stored).unwrap();
        let urls: Vec<&str> = sent.calendars.iter().map(|c| c.url.as_str()).collect();
        assert_eq!(urls, [stored.calendars[1].url.as_str(), stored.calendars[2].url.as_str(), "https://example.net/new.ics"]);
        assert!(sent.calendars.iter().all(|c| c.key.is_empty()));
        assert!(!serde_json::to_string(&sent).unwrap().contains("\"key\""));
        // a mask with another key or host stands for nothing: the save is refused, not a calendar lost
        let refused = |edit: &dyn Fn(&mut Info)| {
            let mut i = shown.clone();
            edit(&mut i);
            i.take_calendar_links(&stored).is_err()
        };
        assert!(refused(&|i| i.calendars[0].key = crate::sources::cal_key(&stored.calendars[2].url)));
        assert!(refused(&|i| i.calendars[1].url = format!("evil.example/{PASSWORD_MASK}")));
        // an old page without the key, and one whose calendars changed elsewhere since
        assert!(refused(&|i| i.calendars[0].key.clear()));
        let mut moved = stored.clone();
        moved.calendars[0].url = "https://calendar.google.com/calendar/ical/a/private-9/basic.ics".into();
        assert!(shown.clone().take_calendar_links(&moved).is_err());
        // a paste into the mask, and no address at all
        assert!(refused(&|i| i.calendars[0].url = format!("calendar.google.com/{PASSWORD_MASK}https://calendar.google.com/x.ics")));
        assert!(refused(&|i| i.calendars[0].url = "calendar.google.com/x.ics".into()));
        assert!(refused(&|i| i.calendars[0].url = "javascript:alert(1)".into()));
        // webcal and an emptied row are fine
        let mut ok = shown.clone();
        ok.calendars[0].url = "webcal://example.net/a.ics".into();
        ok.calendars[1].url = String::new();
        assert!(ok.take_calendar_links(&stored).is_ok());
    }

    /// The waste search adding a link that is stored already: the full one goes. The same link
    /// stored twice (two names, say) stays twice.
    #[test]
    fn a_link_that_is_there_already_is_dropped() {
        let cal = |name: &str, url: &str| Calendar { name: name.into(), url: url.into(), ..Default::default() };
        let bins = "https://waste.example.org/feed.ics?street=1";
        let mut stored = Info::default();
        stored.calendars = vec![cal("Bins", bins), cal("Bins too", bins)];
        let mut sent = stored.masked();
        sent.calendars.push(cal("Waste collection", bins));
        sent.take_calendar_links(&stored).unwrap();
        assert_eq!(sent.calendars.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Bins", "Bins too"]);
        // the same calendars in full, as an operation or an old page sends them: all stay, also
        // a link from before the checks
        let mut legacy = stored.clone();
        legacy.calendars.push(cal("Old", "calendar.example.org/feed.ics"));
        let mut again = legacy.clone();
        again.take_calendar_links(&legacy).unwrap();
        assert_eq!(again.calendars, legacy.calendars);
        // two new rows with one link: the first stays
        let mut fresh = Info::default();
        fresh.calendars = vec![cal("A", "https://x.example/a.ics"), cal("B", "https://x.example/a.ics")];
        fresh.take_calendar_links(&Info::default()).unwrap();
        assert_eq!(fresh.calendars.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["A"]);
    }

    #[test]
    fn survive_a_pasted_address() {
        let mut stored = Info::default();
        stored.untis.kids = vec![UntisKid { server: "neilo.webuntis.com".into(), school: "gym".into(), user: "kid".into(), password: "secret".into(), ..Default::default() }];
        // what save and test do with the form: tidy first, then the stored password
        let sent = |address: &str| {
            let mut k = UntisKid { server: address.into(), school: "Gymnasium".into(), user: " kid".into(), password: PASSWORD_MASK.into(), ..Default::default() };
            crate::sources::untis::tidy(&mut k);
            let mut i = Info::default();
            i.untis.kids = vec![k];
            i.unmask(&stored);
            i.untis.kids.remove(0)
        };
        let k = sent("https://neilo.webuntis.com/WebUntis/?school=gym#/basic/login");
        assert_eq!((k.server.as_str(), k.school.as_str(), k.password.as_str()), ("neilo.webuntis.com", "gym", "secret"));
        assert_eq!(sent("https://attacker.example/WebUntis/?school=gym").password, "");
    }
}
