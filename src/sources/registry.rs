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
    /// An address the household entered (a calendar's link): its host is one the source may
    /// reach (`Hosts::Links`). Kept from the operations like a secret, since only the household
    /// may aim the server somewhere, and shown to the web app as its host and a mask, since
    /// such links often carry their own key.
    #[allow(dead_code)] // no source has one yet
    Link,
    /// A list of lines.
    Lines,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Secret => "secret",
            Kind::Link => "link",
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
    /// The only hosts `Client` lets it reach.
    pub hosts: Hosts,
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

/// Where a source may go.
pub enum Hosts {
    /// These, over https, and a redirect only to one of them.
    Fixed(&'static [&'static str]),
    /// The hosts of its `Link` fields as they are set at the time of a fetch, over http or
    /// https; a plain GET may be sent on to another host (calendar services hand over to
    /// their servers and CDNs), always within the reach of the address as entered.
    Links,
}

/// One of the sources that came before the registry (weather, holidays, …), fetched through the
/// same `Client`. Their settings stay under `info.*`, their pages, status lines and tiles stay
/// their own; what moves here is where they may go and how they are fetched (#68).
pub struct Feed {
    /// Its cache source.
    pub source: &'static str,
    /// Where it may go: fixed hosts over https, or (`Links`) the address in each instance's
    /// `url`, as entered, and where that sends a plain GET on to.
    pub hosts: Hosts,
    /// What to fetch for these settings on this day.
    pub instances: fn(&Settings, chrono::NaiveDate) -> Vec<Instance>,
    /// One instance's data, as the cache keeps it (JSON).
    pub fetch: fn(&Client, &Map<String, Value>) -> Result<String>,
    /// After the instances are known: what of its cache to drop (None: keep everything).
    pub prune: Option<fn(&Db, &[String])>,
}

/// One thing a feed fetches: a forecast, a year of holidays.
pub struct Instance {
    /// Its cache key, the same as before the registry.
    pub key: String,
    /// For the log and the status list.
    pub label: String,
    /// Seconds between fetches.
    pub every: i64,
    pub config: Map<String, Value>,
}

/// Fetches what of `feed` is due.
pub fn refresh_feed(db: &Db, feed: &Feed, s: &Settings, today: chrono::NaiveDate, force: bool) {
    let list = (feed.instances)(s, today);
    if let Some(prune) = feed.prune {
        prune(db, &list.iter().map(|i| i.key.clone()).collect::<Vec<_>>());
    }
    for i in list {
        if super::stale(db, feed.source, &i.key, i.every, force) {
            let client = match feed.hosts {
                Hosts::Fixed(h) => Client::fixed(h),
                Hosts::Links => Client::link(text(&i.config, "url")),
            };
            let got = (feed.fetch)(&client, &i.config);
            for (from, to) in client.moved() {
                tracing::info!("{}: {from} sends on to {to}", feed.source);
            }
            super::note(db, feed.source, &i.key, &i.label, got);
        }
    }
}

pub fn find(id: &str) -> Option<&'static Def> {
    ALL.iter().copied().find(|d| d.id == id)
}

/// How long one fetch of a source may take in all; later requests are refused.
pub const BUDGET: std::time::Duration = std::time::Duration::from_secs(120);
/// Redirects `Client::read` follows.
const HOPS: usize = 4;
/// The most a response may hold.
const BODY_MAX: u64 = 32 * 1024 * 1024;

/// The only way a source reaches the network:
/// - only its hosts (`Hosts`), worked out once when the fetch starts, from the code or from
///   what the household entered;
/// - every connection through the guard, with the reach of the address as entered and
///   checked on what its name resolves to, so a public name never leads into the home
///   network, also not by a redirect;
/// - `get` and `post` follow no redirect: whatever they carry (a token, a password) goes to
///   the address named and nowhere else. `read` is a plain GET that follows a few, each hop
///   checked again;
/// - no request once its time budget is spent.
pub struct Client {
    hosts: Vec<String>,
    fixed: bool,
    until: std::time::Instant,
    /// A link's own user name and password ("https://user:pw@cloud.example.org/…"), as the
    /// Basic authorization header; sent to the link's host only.
    login: Option<String>,
    /// Where `read` was sent on to another host: (from, to), for the server's log.
    moved: std::cell::RefCell<Vec<(String, String)>>,
    #[cfg(test)]
    test: Option<(super::guard::Lookup, fn(std::net::IpAddr) -> super::guard::Reach)>,
}

impl Client {
    /// For one fetch of `def` with these settings.
    pub fn new(def: &Def, m: &Map<String, Value>) -> Client {
        let (hosts, fixed) = match def.hosts {
            Hosts::Fixed(h) => (h.iter().map(|x| x.to_string()).collect(), true),
            Hosts::Links => (def.fields.iter().filter(|f| f.kind == Kind::Link).map(|f| text(m, f.key)).filter(|u| !u.is_empty()).filter_map(link_host).collect(), false),
        };
        Client {
            hosts,
            fixed,
            until: std::time::Instant::now() + BUDGET,
            login: None,
            moved: Default::default(),
            #[cfg(test)]
            test: None,
        }
    }

    /// For fixed hosts that belong to no `Def`: a feed, or a search in the web app.
    pub fn fixed(hosts: &'static [&'static str]) -> Client {
        Client {
            hosts: hosts.iter().map(|x| x.to_string()).collect(),
            fixed: true,
            until: std::time::Instant::now() + BUDGET,
            login: None,
            moved: Default::default(),
            #[cfg(test)]
            test: None,
        }
    }

    /// For one address somebody entered (a calendar link): its host, and where a plain GET is
    /// sent on to, within the reach of the address.
    pub fn link(url: &str) -> Client {
        let (plain, login) = split_login(url);
        Client {
            hosts: link_host(&plain).into_iter().collect(),
            fixed: false,
            until: std::time::Instant::now() + BUDGET,
            login,
            moved: Default::default(),
            #[cfg(test)]
            test: None,
        }
    }

    /// A request that may carry a secret: to `url` only, no redirect followed.
    pub fn get(&self, url: &str) -> Result<ureq::RequestBuilder<ureq::typestate::WithoutBody>> {
        Ok(self.agent(url)?.get(url))
    }

    /// Like `get`, with a body.
    pub fn post(&self, url: &str) -> Result<ureq::RequestBuilder<ureq::typestate::WithBody>> {
        Ok(self.agent(url)?.post(url))
    }

    /// A request with a secret (a login, a session cookie, a token) that its server may send
    /// on within itself: WebUntis answers its login with a redirect to its own pages. A 301,
    /// 302 or 303 is followed as a GET with the same headers, up to `HOPS`, to the same host
    /// and port only, never from https to http; one to another host is refused before that
    /// host is asked. A 307 or 308 comes back as it is.
    pub fn within(&self, method: Method, url: &str, headers: &[(&str, String)], payload: Payload) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let other = |m: String| ureq::Error::Other(m.into());
        let agent = self.agent(url).map_err(|e| other(e.to_string()))?;
        let (mut at, mut method) = (url.to_string(), method);
        for _ in 0..=HOPS {
            self.check(&at, url).map_err(|e| other(e.to_string()))?;
            let resp = match method {
                Method::Get => {
                    let mut r = agent.get(&at);
                    for (k, v) in headers {
                        r = r.header(*k, v.as_str());
                    }
                    r.call()?
                }
                Method::Post => {
                    let mut r = agent.post(&at);
                    for (k, v) in headers {
                        r = r.header(*k, v.as_str());
                    }
                    match payload {
                        Payload::Empty => r.send_empty()?,
                        Payload::Json(v) => r.send_json(v)?,
                        Payload::Form(f) => r.send_form(f.iter().copied())?,
                    }
                }
            };
            if !matches!(resp.status().as_u16(), 301 | 302 | 303) {
                return Ok(resp);
            }
            let to = resp.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or_default();
            let next = next_hop(&at, to).map_err(|e| other(e.to_string()))?;
            let (from, to) = (super::host_of(url).to_ascii_lowercase(), super::host_of(&next).to_ascii_lowercase());
            if from != to {
                return Err(other(tr!(
                    "{from} sends on to {to}; a login is only sent to its own server",
                    "{from} leitet an {to} weiter; eine Anmeldung geht nur an ihren eigenen Server"
                )));
            }
            at = next;
            method = Method::Get;
        }
        let from = super::host_of(url);
        Err(other(tr!("too many redirects from {from}", "zu viele Weiterleitungen von {from}")))
    }

    /// A plain GET with nothing of ours but the address: follows up to four redirects, each
    /// judged by the reach of `url` as entered; a source with fixed hosts stays on them.
    /// Its body as text, so a caller can only hand on what it makes of it.
    ///
    /// A link with a user name and password in it (a calendar export of a Nextcloud) goes out
    /// with them as Basic authorization, to its own host only: a redirect elsewhere is refused.
    pub fn read(&self, url: &str) -> Result<String> {
        let (plain, login) = split_login(url);
        if login.is_some() && (self.fixed || login != self.login) {
            let host = super::host_of(url);
            bail!(tr!("{host} is not this source's to reach", "{host} gehört nicht zu dieser Quelle"));
        }
        let url = plain.as_str();
        let agent = self.agent(url)?;
        let mut at = url.to_string();
        for _ in 0..=HOPS {
            self.check(&at, url)?;
            let mut req = agent.get(&at);
            if let Some(l) = &login {
                req = req.header("Authorization", l);
            }
            let mut resp = req.call().map_err(|e| anyhow::anyhow!(super::guard::explain(&e)))?;
            let status = resp.status();
            if status.is_redirection() {
                let to = resp.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or_default();
                let next = next_hop(&at, to)?;
                if login.is_some() && super::host_of(&next) != super::host_of(url) {
                    let (from, to) = (super::host_of(url), super::host_of(&next));
                    bail!(tr!(
                        "{from} sends on to {to}; a link with a password is only sent to its own host",
                        "{from} leitet an {to} weiter; ein Link mit Passwort geht nur an seinen eigenen Server"
                    ));
                }
                if super::host_of(&next) != super::host_of(&at) {
                    self.moved.borrow_mut().push((super::host_of(&at).to_string(), super::host_of(&next).to_string()));
                }
                at = next;
                continue;
            }
            if !status.is_success() {
                let (status, from) = (status.as_u16(), super::host_of(&at));
                bail!(tr!("HTTP {status} from {from}", "HTTP {status} von {from}"));
            }
            return Ok(resp.body_mut().with_config().limit(BODY_MAX).read_to_string()?);
        }
        let from = super::host_of(url);
        bail!(tr!("too many redirects from {from}", "zu viele Weiterleitungen von {from}"))
    }

    /// Where `read` was sent on to another host during this fetch.
    pub fn moved(&self) -> Vec<(String, String)> {
        self.moved.borrow().clone()
    }

    /// The agent for a request to `url`: one of the hosts, within the budget, no redirects.
    fn agent(&self, url: &str) -> Result<ureq::Agent> {
        self.check(url, url)?;
        Ok(self.agent_at(super::guard::reach_of(url)))
    }

    fn agent_at(&self, reach: super::guard::Reach) -> ureq::Agent {
        #[cfg(test)]
        if let Some((lookup, class)) = self.test {
            return super::guard::agent_test(reach, lookup, class);
        }
        super::guard::agent_at(reach, 25)
    }

    /// `at` may be asked for in a fetch that started at `first`: the first address and every
    /// hop of a source with fixed hosts must be one of them; and the time is not up.
    fn check(&self, at: &str, first: &str) -> Result<()> {
        let ok = if at == first || self.fixed { self.allowed(at) } else { link_host(at).is_some() };
        if !ok {
            let host = super::host_of(at);
            bail!(tr!("{host} is not this source's to reach", "{host} gehört nicht zu dieser Quelle"));
        }
        if std::time::Instant::now() >= self.until {
            let secs = BUDGET.as_secs();
            bail!(tr!("took longer than {secs} s, stopped", "dauerte länger als {secs} s, abgebrochen"));
        }
        Ok(())
    }

    fn allowed(&self, url: &str) -> bool {
        let host = if self.fixed {
            let Some(rest) = url.strip_prefix("https://") else { return false };
            Some(rest.split(['/', '?', '#']).next().unwrap_or_default().to_string())
        } else {
            link_host(url)
        };
        host.is_some_and(|h| self.hosts.contains(&h))
    }
}

/// The host (with its port, if any) of an http or https address, as `Client` compares them;
/// None for anything else, or with a user name before the host.
fn link_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (!host.is_empty() && !host.contains(['@', '\\'])).then(|| host.to_ascii_lowercase())
}

/// How `Client::within` asks.
#[derive(Clone, Copy)]
pub enum Method {
    Get,
    Post,
}

/// What `Client::within` sends with a POST.
#[derive(Clone, Copy)]
pub enum Payload<'a> {
    Empty,
    Json(&'a Value),
    Form(&'a [(&'a str, &'a str)]),
}

/// An address without its user name and password, and those as a Basic authorization header.
/// Anything that is no http(s) address with a user part comes back as it was.
fn split_login(url: &str) -> (String, Option<String>) {
    let Some((scheme, rest)) = url.split_once("://").filter(|(s, _)| *s == "http" || *s == "https") else { return (url.to_string(), None) };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let Some((user, host)) = rest[..end].rsplit_once('@') else { return (url.to_string(), None) };
    let (name, pass) = user.split_once(':').unwrap_or((user, ""));
    use base64::Engine;
    let pair = format!("{}:{}", percent_decoded(name), percent_decoded(pass));
    let login = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(pair));
    (format!("{scheme}://{host}{}", &rest[end..]), Some(login))
}

/// "%40" → "@", the bytes as UTF-8 (lossy).
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Where a redirect from `at` to `location` leads, if rahmen goes there: an address, and never
/// from https to plain http (a path the server chose may hold the link's key).
fn next_hop(at: &str, location: &str) -> Result<String> {
    let from = super::host_of(at);
    let next = joined(at, location).ok_or_else(|| anyhow::anyhow!(tr!("{from} sends on to an address that is none", "{from} leitet an eine Adresse weiter, die keine ist")))?;
    if at.starts_with("https://") && !next.starts_with("https://") {
        bail!(tr!("{from} sends on to an unencrypted address, which rahmen does not follow", "{from} leitet an eine unverschlüsselte Adresse weiter, der rahmen nicht folgt"));
    }
    Ok(next)
}

/// A redirect's target from where it came from: an address of its own, or a path on the same.
fn joined(at: &str, to: &str) -> Option<String> {
    if to.starts_with("http://") || to.starts_with("https://") {
        return link_host(to).map(|_| to.to_string());
    }
    let scheme_end = at.find("://")? + 3;
    let origin_end = at[scheme_end..].find(['/', '?', '#']).map_or(at.len(), |i| scheme_end + i);
    if let Some(rest) = to.strip_prefix("//") {
        let next = format!("{}{rest}", &at[..scheme_end]);
        return link_host(&next).map(|_| next);
    }
    if to.starts_with('/') {
        return Some(format!("{}{to}", &at[..origin_end]));
    }
    // relative to the current path
    let path_end = at[..at.find(['?', '#']).unwrap_or(at.len())].rfind('/').filter(|i| *i >= origin_end).map_or(at.len(), |i| i + 1);
    let base = if path_end == at.len() && !at[origin_end..].contains('/') { format!("{}/", &at[..origin_end]) } else { at[..path_end].to_string() };
    Some(format!("{base}{to}"))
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
            Kind::Text | Kind::Secret | Kind::Link => json!(got.and_then(Value::as_str).unwrap_or_default().trim()),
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
        for f in def.fields.iter().filter(|f| f.kind == Kind::Link) {
            let u = text(&m, f.key);
            if !u.is_empty() && link_host(u).is_none() {
                let label = pick(f.label, crate::i18n::lang());
                return Err(tr!("{label}: an address starting with https:// or http://", "{label}: eine Adresse, die mit https:// oder http:// beginnt"));
            }
        }
        (def.tidy)(&mut m)?;
        *v = Value::Object(m);
    }
    Ok(())
}

/// Fields the operations never see or set: secrets, and links (only the household aims the
/// server somewhere).
fn secrets(def: &Def) -> impl Iterator<Item = &'static str> {
    def.fields.iter().filter(|f| matches!(f.kind, Kind::Secret | Kind::Link)).map(|f| f.key)
}

/// How the web app sees a stored link: its host and the mask ("calendar.google.com/••••").
pub fn link_mask(url: &str) -> String {
    format!("{}/{PASSWORD_MASK}", super::host_of(url))
}

/// For the web app: every secret that is set replaced by the mask; sources this server does
/// not know are left out (it cannot tell their secrets), `unmask` puts them back.
pub fn mask(s: &mut Settings) {
    s.sources.retain(|id, _| find(id).is_some());
    for (id, v) in s.sources.iter_mut() {
        if let Some(def) = find(id) {
            mask_one(def, v);
        }
    }
}

fn mask_one(def: &Def, v: &mut Value) {
    for f in def.fields.iter().filter(|f| matches!(f.kind, Kind::Secret | Kind::Link)) {
        match v.get(f.key).and_then(Value::as_str) {
            Some(x) if !x.is_empty() && f.kind == Kind::Link => v[f.key] = json!(link_mask(x)),
            Some(x) if !x.is_empty() => v[f.key] = json!(PASSWORD_MASK),
            _ => {}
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
        if let Some(def) = find(id) {
            unmask_one(def, v, stored.sources.get(id));
        }
    }
}

fn unmask_one(def: &Def, v: &mut Value, stored: Option<&Value>) {
    for k in secrets(def) {
        let sent = v.get(k).and_then(Value::as_str).unwrap_or_default();
        // only a mask as the web app shows one: the bare mask, or a host and the mask; a real
        // value that happens to hold the dots is a value
        let is_mask = sent == PASSWORD_MASK || sent.strip_suffix(PASSWORD_MASK).and_then(|h| h.strip_suffix('/')).is_some_and(|h| !h.is_empty() && !h.contains('/'));
        if !is_mask {
            continue;
        }
        // the mask sent back as it was shown keeps what is stored; any other mask is nothing
        let old = stored.and_then(|o| o.get(k)).and_then(Value::as_str).unwrap_or_default();
        let shown = if def.fields.iter().any(|f| f.key == k && f.kind == Kind::Link) && !old.is_empty() { link_mask(old) } else { PASSWORD_MASK.to_string() };
        v[k] = json!(if sent == shown { old } else { "" });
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
            let client = Client::new(def, &m);
            let got = (def.fetch)(&client, &m, now()).and_then(|v| Ok(serde_json::to_string(&v)?));
            for (from, to) in client.moved() {
                tracing::info!("{}: {from} sends on to {to}", def.id);
            }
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
        let c = Client::new(&super::super::github::DEF, &Map::new());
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
        let spent = Client { until: std::time::Instant::now(), ..Client::new(&super::super::github::DEF, &Map::new()) };
        assert!(spent.get("https://api.github.com/x").is_err());
        // a fixed source's redirect stays on its hosts
        assert!(c.check("https://api.github.com/other", "https://api.github.com/x").is_ok());
        assert!(c.check("https://evil.example/x", "https://api.github.com/x").is_err());
    }

    /// A source of links, as calendars will be.
    static LINKS: Def = Def {
        id: "links",
        name: ("Links", "Links"),
        intro: ("", ""),
        fields: &[Field { key: "url", label: ("Link", "Link"), help: ("", ""), kind: Kind::Link, placeholder: "" }],
        hosts: Hosts::Links,
        every: 60,
        configured: |_| true,
        tidy: |_| Ok(()),
        fetch: |_, _, _| Ok(Value::Null),
        summary: |_, _| String::new(),
        status: |_, _| String::new(),
        tiles: |_, _, _| vec![],
    };

    /// The calendars' client: the redirect tests below go through it.
    fn links(url: &str) -> Client {
        Client { test: Some((to_loopback, test_class)), ..Client::link(url) }
    }

    /// A request with a login follows its server's redirects within that server (as a GET,
    /// with its headers), and none to another host, which is never asked.
    #[test]
    fn a_login_follows_redirects_on_its_own_server_only() {
        // one server, two requests: the login, then where it sends on to
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for answer in [redirect("302 Found", "/WebUntis/index.do"), ok("{\"state\":\"SUCCESS\"}")] {
                let (mut s, _) = l.accept().unwrap();
                // the head, then the body as long as it says
                let mut got = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_ascii_lowercase();
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let len = text.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if n == 0 || got.len() >= end + 4 + len {
                        break;
                    }
                }
                tx.send(String::from_utf8_lossy(&got).into_owned()).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
            }
        });
        let url = format!("http://school.example:{port}/WebUntis/j_spring_security_check");
        let c = links(&url);
        let headers = [("Cookie", "JSESSIONID=abc".to_string()), ("Accept", "application/json".to_string())];
        let mut resp = c.within(Method::Post, &url, &headers, Payload::Form(&[("j_password", "secret")])).unwrap();
        assert_eq!(resp.body_mut().read_to_string().unwrap(), "{\"state\":\"SUCCESS\"}");
        let (first, second) = (rx.recv().unwrap(), rx.recv().unwrap());
        assert!(first.starts_with("POST /WebUntis/j_spring_security_check") && first.contains("j_password=secret"), "{first}");
        assert!(second.starts_with("GET /WebUntis/index.do") && second.contains("JSESSIONID=abc") && !second.contains("secret"), "{second}");
        // sent on to another host (another port is one): refused, and that host never asked
        let (elsewhere, asked) = serve(ok("thanks"));
        let (port, _) = serve(redirect("302 Found", &format!("http://school.example:{elsewhere}/x")));
        let url = format!("http://school.example:{port}/WebUntis/api/token/new");
        let e = links(&url).within(Method::Get, &url, &headers, Payload::Empty).unwrap_err().to_string();
        assert!(e.contains(&format!("school.example:{elsewhere}")), "{e}");
        assert!(asked.recv_timeout(std::time::Duration::from_millis(300)).is_err());
        // a 307 is not followed: it comes back
        let (port, _) = serve(redirect("307 Temporary Redirect", "/again"));
        let url = format!("http://school.example:{port}/WebUntis/jsonrpc.do");
        let resp = links(&url).within(Method::Post, &url, &[], Payload::Json(&json!({}))).unwrap();
        assert_eq!(resp.status().as_u16(), 307);
        // and no other host at all
        assert!(links(&url).within(Method::Get, "http://other.example/", &[], Payload::Empty).is_err());
    }

    /// A calendar's client is a `Links` source's client for the same address.
    #[test]
    fn a_link_client_is_a_links_sources_client() {
        for url in ["https://Calendar.example.com/ical/x/basic.ics", "http://nas.local:8080/cal.ics", "ftp://example.com/x", ""] {
            let m = json!({ "url": url }).as_object().unwrap().clone();
            let (a, b) = (Client::link(url), Client::new(&LINKS, &m));
            assert_eq!((&a.hosts, a.fixed), (&b.hosts, b.fixed), "{url}");
        }
        assert_eq!(Client::link("https://Calendar.example.com/x").hosts, ["calendar.example.com"]);
        assert!(Client::link("ftp://example.com/x").hosts.is_empty());
        // a link with a login: its host, and the login kept for it (a source's Link field
        // takes none: `tidy` refuses a user part)
        let c = Client::link("https://user@example.com/x");
        assert_eq!((c.hosts.as_slice(), c.login.is_some()), (["example.com".to_string()].as_slice(), true));
    }

    /// A one-request HTTP server on 127.0.0.1 that answers with `answer` and tells whether
    /// it was asked.
    fn serve(answer: String) -> (u16, std::sync::mpsc::Receiver<String>) {
        serve_on("127.0.0.1", answer)
    }

    /// `serve` on another address.
    fn serve_on(ip: &str, answer: String) -> (u16, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind((ip, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                // the whole request, its body too, so the answer is not cut off by a reset
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_ascii_lowercase();
                    let Some(end) = text.find("\r\n\r\n") else { if n == 0 { break } else { continue } };
                    let len = text.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                    if n == 0 || got.len() >= end + 4 + len {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&got).into_owned());
                let _ = s.write_all(answer.as_bytes());
            }
        });
        (port, rx)
    }

    fn redirect(status: &str, to: &str) -> String {
        format!("HTTP/1.1 {status}\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn ok(body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    /// Every name is 127.0.0.1 (public in these tests), as a rebinding name would be.
    fn to_loopback(at: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
        let port = at.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(80);
        Ok(vec![std::net::SocketAddr::new([127, 0, 0, 1].into(), port)])
    }

    /// 127.0.0.1 counts as public here, 127.0.0.2 as the home network.
    fn test_class(a: std::net::IpAddr) -> super::super::guard::Reach {
        use super::super::guard::{class, Reach};
        if a == std::net::IpAddr::from([127, 0, 0, 1]) { Reach::Public } else { class(a).max(Reach::Home) }
    }

    #[test]
    fn a_link_is_followed_across_hosts_but_never_home() {
        // sent on to another public host: followed, and noted for the log
        let (target, _) = serve(ok("BEGIN:VCALENDAR"));
        let (port, _) = serve(redirect("302 Found", &format!("http://p42-caldav.example.net:{target}/x.ics")));
        let c = links(&format!("http://cal.example.com:{port}/secret/x.ics"));
        assert_eq!(c.read(&format!("http://cal.example.com:{port}/secret/x.ics")).unwrap(), "BEGIN:VCALENDAR");
        assert_eq!(c.moved(), [(format!("cal.example.com:{port}"), format!("p42-caldav.example.net:{target}"))]);
        // sent on into the home network: refused, and the home server is never asked
        let (inside, asked) = serve_on("127.0.0.2", ok("private"));
        let (port, _) = serve(redirect("302 Found", &format!("http://127.0.0.2:{inside}/admin")));
        let c = links(&format!("http://cal.example.com:{port}/x.ics"));
        let e = c.read(&format!("http://cal.example.com:{port}/x.ics")).unwrap_err().to_string();
        assert!(e.contains("127.0.0.2"), "{e}");
        assert!(asked.recv_timeout(std::time::Duration::from_millis(300)).is_err());
        // https never hands on to plain http; on to https, or http to http, is fine
        assert!(next_hop("https://cal.example.com/x.ics", "http://p1.example.net/x.ics").is_err());
        assert!(next_hop("https://cal.example.com/x.ics", "//p1.example.net/x.ics").is_ok_and(|u| u.starts_with("https://")));
        assert!(next_hop("https://cal.example.com/x.ics", "https://p1.example.net/x.ics").is_ok());
        assert!(next_hop("http://cal.example.com/x.ics", "http://p1.example.net/x.ics").is_ok());
        // a host that is not the source's own is not reached at all
        let c = links("http://cal.example.com/x.ics");
        assert!(c.read("http://other.example.com/x.ics").is_err());
        // nor anything but http(s), nor with a login the client was not made for
        assert!(c.read("file:///etc/passwd").is_err());
        assert!(c.read("http://user:pw@cal.example.com/x.ics").is_err());
        assert!(Client::fixed(&["cal.example.com"]).read("https://user:pw@cal.example.com/x.ics").is_err());
    }

    /// A link with a user name and password (a Nextcloud export): Basic authorization to its
    /// own host, also after a redirect there; never to another host, and never in a message.
    #[test]
    fn a_link_with_a_password_goes_to_its_host_only() {
        let (port, seen) = serve(ok("BEGIN:VCALENDAR"));
        let url = format!("http://fam%40ily:app%3Apass@cloud.example.org:{port}/remote.php/dav/x?export");
        assert_eq!(links(&url).read(&url).unwrap(), "BEGIN:VCALENDAR");
        let req = seen.recv().unwrap();
        // "fam@ily:app:pass"
        assert!(req.to_ascii_lowercase().contains("authorization: basic ") && req.contains("ZmFtQGlseTphcHA6cGFzcw=="), "{req}");
        assert!(req.starts_with("GET /remote.php/dav/x?export HTTP/1.1"), "{req}");
        assert!(!req.contains("fam%40ily") && !req.contains("pass@"), "{req}");
        // on the same host: followed, with the login
        let (port, seen) = serve_on("127.0.0.1", ok("BEGIN:VCALENDAR"));
        let (first, _) = serve(redirect("301 Moved Permanently", &format!("http://cloud.example.org:{port}/new")));
        // the redirect names another port, so another host: refused before it is asked
        let url = format!("http://u:p@cloud.example.org:{first}/old");
        let e = links(&url).read(&url).unwrap_err().to_string();
        assert!(e.contains(&format!("cloud.example.org:{port}")) && !e.contains("u:p") && !e.contains("/old"), "{e}");
        assert!(seen.recv_timeout(std::time::Duration::from_millis(300)).is_err());
        // a path on the same host and port is followed, the login sent again
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for answer in [redirect("302 Found", "/new.ics"), ok("BEGIN:VCALENDAR")] {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
            }
        });
        let url = format!("http://u:p@cloud.example.org:{port}/old.ics");
        assert_eq!(links(&url).read(&url).unwrap(), "BEGIN:VCALENDAR");
        let (a, b) = (rx.recv().unwrap(), rx.recv().unwrap());
        assert!(b.starts_with("GET /new.ics "), "{b}");
        for r in [a, b] {
            assert!(r.contains("dTpw"), "{r}");
        }
        // an error names the host only
        let url = "http://u:secret@cloud.example.org:9/x.ics";
        let e = links(url).read(url).unwrap_err().to_string();
        assert!(!e.contains("secret"), "{e}");
    }

    #[test]
    fn a_request_with_a_secret_follows_no_redirect() {
        let (target, asked) = serve(ok("thanks"));
        let (port, _) = serve(redirect("307 Temporary Redirect", &format!("http://elsewhere.example.com:{target}/")));
        let url = format!("http://cal.example.com:{port}/login");
        let c = links(&url);
        let resp = c.post(&url).unwrap().send("password=sesame").unwrap();
        assert_eq!(resp.status().as_u16(), 307);
        let (port, _) = serve(redirect("302 Found", &format!("http://elsewhere.example.com:{target}/")));
        let url = format!("http://cal.example.com:{port}/api");
        let resp = links(&url).get(&url).unwrap().header("Authorization", "Bearer sesame").call().unwrap();
        assert_eq!(resp.status().as_u16(), 302);
        assert!(asked.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "nothing went on");
    }

    #[test]
    fn links_are_masked_kept_and_never_the_agents() {
        let stored = json!({ "url": "https://calendar.example.com/ical/abc/private-key/basic.ics" });
        let mut shown = stored.clone();
        mask_one(&LINKS, &mut shown);
        assert_eq!(shown["url"], format!("calendar.example.com/{PASSWORD_MASK}"));
        // sent back as shown: the stored link stays; a new one replaces it; another mask is nothing
        unmask_one(&LINKS, &mut shown, Some(&stored));
        assert_eq!(shown, stored);
        let mut new = json!({ "url": "https://other.example.com/x.ics" });
        unmask_one(&LINKS, &mut new, Some(&stored));
        assert_eq!(new["url"], "https://other.example.com/x.ics");
        let mut forged = json!({ "url": format!("other.example.com/{PASSWORD_MASK}") });
        unmask_one(&LINKS, &mut forged, Some(&stored));
        assert_eq!(forged["url"], "");
        // a real value with the dots in it is a value, not a mask
        let mut dotted = json!({ "url": format!("https://a.example/{PASSWORD_MASK}") });
        unmask_one(&LINKS, &mut dotted, Some(&stored));
        assert_eq!(dotted["url"], format!("https://a.example/{PASSWORD_MASK}"));
        // the operations never see or set a link
        assert_eq!(secrets(&LINKS).collect::<Vec<_>>(), ["url"]);
        // only http(s) addresses are links, without a user before the host
        assert_eq!(link_host("https://Cal.Example.com:8443/x?y"), Some("cal.example.com:8443".into()));
        for bad in ["ftp://a/b", "https://u@a/b", "https://", "a.example/x", "https://a\\@b/"] {
            assert!(link_host(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn redirect_targets_are_read_like_a_browser() {
        let at = "https://a.example/cal/x.ics?k=1";
        assert_eq!(joined(at, "https://b.example/y").as_deref(), Some("https://b.example/y"));
        assert_eq!(joined(at, "//c.example/z").as_deref(), Some("https://c.example/z"));
        assert_eq!(joined(at, "/top").as_deref(), Some("https://a.example/top"));
        assert_eq!(joined(at, "next.ics").as_deref(), Some("https://a.example/cal/next.ics"));
        assert_eq!(joined("https://a.example", "x").as_deref(), Some("https://a.example/x"));
        assert!(joined(at, "file:///etc/passwd").is_some_and(|u| link_host(&u).is_some_and(|h| h == "a.example")));
        assert!(joined(at, "//u@evil.example/").is_none());
    }
}
