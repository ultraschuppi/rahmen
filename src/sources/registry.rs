//! Sources that describe themselves (#68): what the web app asks for, which of it is secret,
//! where those secrets may go, how often to fetch, and the tiles made from what was fetched.
//! Their settings live in `settings.sources.<id>`, one JSON object each. Masking, the agents'
//! view of the settings, refreshing, status lines and tiles are done here once for all of them,
//! so a new source is a file with its `Def` and a line in `ALL`.

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::db::{now, Db};
use crate::i18n::Lang;
use crate::settings::{Settings, PASSWORD_MASK};
use crate::tiles::Tile;

/// Every source of this kind; the order is the web app's.
pub static ALL: &[&Def] = &[&super::github::DEF];

/// English and German.
pub type Text = (&'static str, &'static str);

pub fn pick(t: Text, l: Lang) -> &'static str {
    match l {
        Lang::En => t.0,
        Lang::De => t.1,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// One line of text.
    #[allow(dead_code)] // no source has one yet
    Text,
    /// Like a password: masked towards the web app, never through the operations, and only
    /// ever sent to the source's `hosts`.
    Secret,
    /// A list of lines.
    Lines,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Secret => "secret",
            Kind::Lines => "lines",
        }
    }
}

pub struct Field {
    pub key: &'static str,
    pub label: Text,
    pub help: Text,
    pub kind: Kind,
    pub placeholder: &'static str,
}

pub struct Def {
    /// Also its cache source and its key under `settings.sources`.
    pub id: &'static str,
    pub name: Text,
    /// What it does, for its page in the web app (may hold simple markup).
    pub intro: Text,
    pub fields: &'static [Field],
    /// The only hosts `Client` lets it reach, over https.
    pub hosts: &'static [&'static str],
    /// Seconds between fetches.
    pub every: i64,
    /// Whether it is set up well enough to fetch.
    pub configured: fn(&Map<String, Value>) -> bool,
    /// Checks and tidies what was saved (fields already have their types); an error is shown.
    pub tidy: fn(&mut Map<String, Value>) -> Result<(), String>,
    pub fetch: fn(&Client, &Map<String, Value>, i64) -> Result<Value>,
    /// One line for the Info overview, when set up.
    pub summary: fn(&Map<String, Value>, Lang) -> String,
    /// One line about what was fetched, for the status list.
    pub status: fn(&Value, Lang) -> String,
    /// Its `rahmen.<id>…` tiles from the settings and the last data fetched, and when that was.
    pub tiles: fn(&Map<String, Value>, &Value, i64) -> Vec<Tile>,
}

pub fn find(id: &str) -> Option<&'static Def> {
    ALL.iter().copied().find(|d| d.id == id)
}

/// How long one fetch of a source may take in all; later requests are refused.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(120);

/// The only way a source reaches the network: https to one of its hosts, no redirects (a
/// request sent on would carry its secrets elsewhere), one connection for a whole fetch, and
/// no request once its time budget is spent.
pub struct Client {
    hosts: &'static [&'static str],
    agent: ureq::Agent,
    until: std::time::Instant,
}

impl Client {
    pub fn new(def: &Def) -> Client {
        let agent = ureq::config::Config::builder()
            .timeout_global(Some(std::time::Duration::from_secs(25)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(concat!("rahmen/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        Client { hosts: def.hosts, agent, until: std::time::Instant::now() + BUDGET }
    }

    pub fn get(&self, url: &str) -> Result<ureq::RequestBuilder<ureq::typestate::WithoutBody>> {
        if !self.allowed(url) {
            bail!("{} is not this source's to reach", super::host_of(url));
        }
        if std::time::Instant::now() >= self.until {
            let secs = BUDGET.as_secs();
            bail!(tr!("took longer than {secs} s, stopped", "dauerte länger als {secs} s, abgebrochen"));
        }
        Ok(self.agent.get(url))
    }

    fn allowed(&self, url: &str) -> bool {
        let Some(rest) = url.strip_prefix("https://") else { return false };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        self.hosts.contains(&host)
    }
}

/// A source's settings, always an object (empty when never set up).
pub fn config<'a>(s: &'a Settings, def: &Def) -> std::borrow::Cow<'a, Map<String, Value>> {
    match s.sources.get(def.id) {
        Some(Value::Object(m)) => std::borrow::Cow::Borrowed(m),
        _ => std::borrow::Cow::Owned(Map::new()),
    }
}

/// A string field, trimmed.
pub fn text<'a>(m: &'a Map<String, Value>, key: &str) -> &'a str {
    m.get(key).and_then(Value::as_str).unwrap_or_default().trim()
}

/// A list field.
pub fn lines(m: &Map<String, Value>, key: &str) -> Vec<String> {
    m.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// Only the fields the source has, each of its type: strings trimmed, lists without empty lines.
fn shaped(def: &Def, v: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    for f in def.fields {
        let got = v.get(f.key);
        let value = match f.kind {
            Kind::Text | Kind::Secret => json!(got.and_then(Value::as_str).unwrap_or_default().trim()),
            Kind::Lines => {
                let items: Vec<&str> = match got {
                    Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect(),
                    Some(Value::String(s)) => s.lines().collect(),
                    _ => vec![],
                };
                json!(items.into_iter().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>())
            }
        };
        out.insert(f.key.into(), value);
    }
    out
}

/// Before saving: every field gets its type, each source checks the rest. Sources this server
/// does not know (a newer one's, before a downgrade) stay as they are.
pub fn tidy(s: &mut Settings) -> Result<(), String> {
    for (id, v) in s.sources.iter_mut() {
        let Some(def) = find(id) else { continue };
        let mut m = shaped(def, v);
        (def.tidy)(&mut m)?;
        *v = Value::Object(m);
    }
    Ok(())
}

fn secrets(def: &Def) -> impl Iterator<Item = &'static str> {
    def.fields.iter().filter(|f| f.kind == Kind::Secret).map(|f| f.key)
}

/// For the web app: every secret that is set replaced by the mask; sources this server does
/// not know are left out (it cannot tell their secrets), `unmask` puts them back.
pub fn mask(s: &mut Settings) {
    s.sources.retain(|id, _| find(id).is_some());
    for (id, v) in s.sources.iter_mut() {
        let Some(def) = find(id) else { continue };
        for k in secrets(def) {
            if v.get(k).and_then(Value::as_str).is_some_and(|x| !x.is_empty()) {
                v[k] = json!(PASSWORD_MASK);
            }
        }
    }
}

/// Where the web app sent the mask back, the stored secret stays. A mask with nothing stored
/// (or for a source that has none) becomes empty. Unknown sources are taken as stored.
pub fn unmask(s: &mut Settings, stored: &Settings) {
    s.sources.retain(|id, _| find(id).is_some());
    for (id, v) in &stored.sources {
        if find(id).is_none() {
            s.sources.insert(id.clone(), v.clone());
        }
    }
    for (id, v) in s.sources.iter_mut() {
        let Some(def) = find(id) else { continue };
        for k in secrets(def) {
            if v.get(k).and_then(Value::as_str) == Some(PASSWORD_MASK) {
                v[k] = stored.sources.get(id).and_then(|o| o.get(k)).cloned().unwrap_or(json!(""));
            }
        }
    }
}

/// The settings as operations hand them out: no secret, not even whether one is set.
pub fn public(s: &Settings) -> Value {
    let mut out = Map::new();
    for (id, v) in &s.sources {
        let Some(def) = find(id) else { continue };
        let mut v = v.clone();
        if let Value::Object(m) = &mut v {
            for k in secrets(def) {
                m.remove(k);
            }
        }
        out.insert(id.clone(), v);
    }
    Value::Object(out)
}

/// The secrets an operation's patch would touch: `sources.<id>.<secret>`.
pub fn secrets_in(patch: &Value) -> Vec<String> {
    let Some(Value::Object(sources)) = patch.get("sources") else { return vec![] };
    let mut out = vec![];
    for (id, v) in sources {
        let Some(def) = find(id) else { continue };
        for k in secrets(def) {
            if !v.is_object() || v.get(k).is_some() {
                out.push(format!("sources.{id}.{k}"));
            }
        }
    }
    out
}

/// After an operation changed settings: every secret exactly as stored.
pub fn keep_secrets(new: &mut Settings, stored: &Settings) {
    for def in ALL {
        let old = stored.sources.get(def.id);
        match new.sources.get_mut(def.id) {
            Some(Value::Object(m)) => {
                for k in secrets(def) {
                    match old.and_then(|o| o.get(k)) {
                        Some(x) => m.insert(k.into(), x.clone()),
                        None => m.remove(k),
                    };
                }
            }
            _ => match old {
                Some(o) => {
                    new.sources.insert(def.id.into(), o.clone());
                }
                None => {
                    new.sources.remove(def.id);
                }
            },
        }
    }
}

/// The cache key: changes with any setting, so new settings never show the old ones' data.
pub fn key(m: &Map<String, Value>) -> String {
    super::short_hash(&Value::Object(m.clone()).to_string())
}

pub fn refresh(db: &Db, s: &Settings, force: bool) {
    for def in ALL {
        let m = config(s, def);
        let keep: Vec<String> = (def.configured)(&m).then(|| key(&m)).into_iter().collect();
        db.cache_retain(def.id, &keep);
        let Some(k) = keep.first() else { continue };
        if super::stale(db, def.id, k, def.every, force) {
            let got = (def.fetch)(&Client::new(def), &m, now()).and_then(|v| Ok(serde_json::to_string(&v)?));
            super::note(db, def.id, k, pick(def.name, crate::i18n::household()), got);
        }
    }
}

/// (source, cache key, name, summary) for each source set up.
pub fn status(db: &Db, s: &Settings, l: Lang) -> Vec<(&'static str, String, String, String)> {
    ALL.iter()
        .filter_map(|def| {
            let m = config(s, def);
            if !(def.configured)(&m) {
                return None;
            }
            let k = key(&m);
            let sum = data(db, def, &m).map(|(v, _)| (def.status)(&v, l)).unwrap_or_default();
            Some((def.id, k, pick(def.name, l).to_string(), sum))
        })
        .collect()
}

/// The last data fetched for these settings, and when.
fn data(db: &Db, def: &Def, m: &Map<String, Value>) -> Option<(Value, i64)> {
    let row = db.cache_get(def.id, &key(m))?;
    Some((serde_json::from_str(&row.json?).ok()?, row.ok_at?))
}

/// The tiles of every source set up that has fetched something.
pub fn tiles(db: &Db, s: &Settings) -> Vec<Tile> {
    ALL.iter()
        .flat_map(|def| {
            let m = config(s, def);
            match (def.configured)(&m).then(|| data(db, def, &m)).flatten() {
                Some((v, at)) => (def.tiles)(&m, &v, at),
                None => vec![],
            }
        })
        .collect()
}

/// What the web app needs to draw the sources' pages and their lines on the Info overview.
pub fn described(s: &Settings, l: Lang) -> Value {
    ALL.iter()
        .map(|def| {
            let m = config(s, def);
            let on = (def.configured)(&m);
            json!({
                "id": def.id,
                "name": pick(def.name, l),
                "intro": pick(def.intro, l),
                "configured": on,
                "summary": if on { (def.summary)(&m, l) } else { String::new() },
                "fields": def.fields.iter().map(|f| json!({
                    "key": f.key,
                    "label": pick(f.label, l),
                    "help": pick(f.help, l),
                    "kind": f.kind.name(),
                    "placeholder": f.placeholder,
                })).collect::<Vec<_>>(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(v: Value) -> Settings {
        let mut s = Settings::default();
        s.sources.insert("github".into(), v);
        s
    }

    #[test]
    fn fields_get_their_types_and_strangers_stay() {
        let mut s = with(json!({ "token": " sesame ", "repos": "a/b\n\n c/d ", "extra": 1 }));
        s.sources.insert("newer".into(), json!({ "key": "theirs" }));
        tidy(&mut s).unwrap();
        assert_eq!(s.sources["github"], json!({ "token": "sesame", "repos": ["a/b", "c/d"] }));
        // a newer server's source, after a downgrade: kept as it is, shown to nobody
        assert_eq!(s.sources["newer"], json!({ "key": "theirs" }));
        let mut shown = s.clone();
        mask(&mut shown);
        assert!(!shown.sources.contains_key("newer"));
        assert!(!public(&s).to_string().contains("theirs"));
        unmask(&mut shown, &s);
        assert_eq!(shown.sources["newer"], json!({ "key": "theirs" }));
        // too many repositories
        let mut s = with(json!({ "token": "x", "repos": (0..101).map(|i| format!("o/r{i}")).collect::<Vec<_>>() }));
        assert!(tidy(&mut s).is_err());
    }

    #[test]
    fn secrets_are_masked_kept_and_never_public() {
        let stored = with(json!({ "token": "sesame", "repos": ["a/b"] }));
        let mut shown = stored.clone();
        mask(&mut shown);
        assert_eq!(shown.sources["github"]["token"], PASSWORD_MASK);
        assert_eq!(shown.sources["github"]["repos"], json!(["a/b"]));
        unmask(&mut shown, &stored);
        assert_eq!(shown, stored);
        // a mask with nothing stored is not a secret
        let mut fresh = with(json!({ "token": PASSWORD_MASK }));
        unmask(&mut fresh, &Settings::default());
        assert_eq!(fresh.sources["github"]["token"], "");
        // empty stays empty: the web app tells "not set" from "set"
        let mut off = with(json!({ "token": "" }));
        mask(&mut off);
        assert_eq!(off.sources["github"]["token"], "");

        let p = public(&stored).to_string();
        assert!(!p.contains("sesame") && !p.contains("token") && p.contains("a/b"), "{p}");
    }

    #[test]
    fn an_operation_cannot_reach_a_secret() {
        assert_eq!(secrets_in(&json!({ "sources": { "github": { "token": "x" } } })), ["sources.github.token"]);
        assert_eq!(secrets_in(&json!({ "sources": { "github": null } })), ["sources.github.token"]);
        assert!(secrets_in(&json!({ "sources": { "github": { "repos": [] } } })).is_empty());
        let stored = with(json!({ "token": "sesame", "repos": [] }));
        let mut new = with(json!({ "token": "other", "repos": ["a/b"] }));
        keep_secrets(&mut new, &stored);
        assert_eq!(new.sources["github"], json!({ "token": "sesame", "repos": ["a/b"] }));
        let mut gone = Settings::default();
        keep_secrets(&mut gone, &stored);
        assert_eq!(gone.sources["github"]["token"], "sesame");
        let mut planted = with(json!({ "token": "other" }));
        keep_secrets(&mut planted, &Settings::default());
        assert!(planted.sources["github"].get("token").is_none());
    }

    #[test]
    fn a_client_reaches_its_hosts_alone() {
        let c = Client::new(&super::super::github::DEF);
        assert!(c.allowed("https://api.github.com/repos/a/b/events"));
        for bad in [
            "http://api.github.com/x",
            "https://api.github.com.evil.example/x",
            "https://evil.example/api.github.com",
            "https://api.github.com@evil.example/",
            "https://user@api.github.com/",
            "https://api.github.com:443/x",
            "https://api.github.com./x",
            "https://API.GITHUB.COM/x",
            "https://api.github.com\\@evil.example/",
            "https://evil.example\\api.github.com/",
        ] {
            assert!(!c.allowed(bad), "{bad}");
        }
        assert!(c.get("https://evil.example/").is_err());
        // once the budget is spent, nothing more
        let spent = Client { until: std::time::Instant::now(), ..Client::new(&super::super::github::DEF) };
        assert!(spent.get("https://api.github.com/x").is_err());
    }
}
