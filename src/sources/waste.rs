//! Finding a waste collection calendar. Every provider ends in an iCal subscription link,
//! which rahmen then reads like any other calendar (`ical::fetch`, the one place calendars
//! are fetched), marked as a waste calendar. The providers:
//! - `link`: any service that publishes its pickups as an iCal link; the household pastes it.
//! - `awb-ka`: the AWB Landkreis Karlsruhe, whose "WasteManagement" web application (Athos)
//!   ends in an iCal link per address; town, street and house number.
//! - `openerz`: OpenERZ (openerz.metaodi.ch), an open, documented API (MIT, OpenAPI at
//!   /swagger.json) with the official calendars of over 500 Swiss municipalities; municipality,
//!   then its collection area (a street, a postcode or a zone) where it has several.
//!
//! Only services with an official or openly documented interface belong here: no scraping.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

use crate::db::Db;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// No search: the household enters the service's iCal link.
    Link,
    /// The Athos address form; `base` is the servlet behind it.
    Athos { base: &'static str },
    /// The OpenERZ API.
    OpenErz,
}

#[derive(Clone, Copy, Debug)]
pub struct Provider {
    pub id: &'static str,
    /// The service's own name; `None` for the generic link, named in the request's language.
    pub name: Option<&'static str>,
    pub kind: Kind,
}

pub const PROVIDERS: &[Provider] = &[
    Provider { id: "link", name: None, kind: Kind::Link },
    Provider {
        id: "awb-ka",
        name: Some("AWB Landkreis Karlsruhe (DE)"),
        kind: Kind::Athos { base: "https://waste.awb-landkreis-karlsruhe.de/WasteManagementKarlsruheHaushalteBlank/WasteManagementServlet" },
    },
    Provider { id: "openerz", name: Some("OpenERZ – Schweiz / Suisse / Svizzera (CH)"), kind: Kind::OpenErz },
];

const OPENERZ: &str = "https://openerz.metaodi.ch/api";

/// The searches' hosts: the providers' own, nothing else.
pub const HOSTS: &[&str] = &["waste.awb-landkreis-karlsruhe.de", "openerz.metaodi.ch"];

fn client() -> super::registry::Client {
    super::registry::Client::fixed(HOSTS)
}

pub fn provider(id: &str) -> Result<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id).ok_or_else(|| anyhow!(tr!("Unknown provider", "Unbekannter Anbieter")))
}

/// The providers for the web app: what each asks for.
pub fn list() -> Vec<Value> {
    PROVIDERS
        .iter()
        .map(|p| {
            let name = p.name.map(str::to_string).unwrap_or_else(|| tr!("Any service with an iCal link", "Beliebiger Dienst mit iCal-Link"));
            let (search, number) = match p.kind {
                Kind::Link => (false, false),
                Kind::Athos { .. } => (true, true),
                Kind::OpenErz => (true, false),
            };
            json!({ "id": p.id, "name": name, "search": search, "number": number })
        })
        .collect()
}

/// One choice in a list: what goes back to the server and what the household reads.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Item {
    pub id: String,
    pub label: String,
}

impl Item {
    fn same(s: String) -> Item {
        Item { id: s.clone(), label: s }
    }
}

/// The towns the provider serves.
pub fn towns(db: &Db, p: &Provider) -> Result<Vec<Item>> {
    match p.kind {
        Kind::Link => Ok(vec![]),
        Kind::Athos { .. } => Ok(athos_towns(p)?.into_iter().map(Item::same).collect()),
        Kind::OpenErz => Ok(erz_towns(&erz_regions(db)?, &chrono::Local::now().date_naive().to_string())),
    }
}

/// Whether the address searches that are read from web pages still find their towns.
pub fn look(db: &Db) -> Vec<(String, crate::source_check::Look)> {
    use crate::source_check::State;
    let of = |p: &Provider| match towns(db, p) {
        Ok(t) if t.is_empty() => Err((State::Changed, format!("{}: no towns in the address search", p.id))),
        Ok(_) => Ok(()),
        Err(e) => Err((state_of(&e), format!("{}: {e:#}", p.id))),
    };
    PROVIDERS.iter().filter(|p| matches!(p.kind, Kind::Athos { .. })).map(|p| (p.name.unwrap_or(p.id).to_string(), of(p))).collect()
}

/// The streets (collection areas) of a town, and a hint what they mean. Empty when the town
/// needs no choice.
pub fn streets(db: &Db, p: &Provider, town: &str) -> Result<(Vec<Item>, Option<String>)> {
    match p.kind {
        Kind::Link => Ok((vec![], None)),
        Kind::Athos { .. } => Ok((athos_streets(p, town)?.into_iter().map(Item::same).collect(), None)),
        Kind::OpenErz => {
            let regions = erz_regions(db)?;
            let region = regions.iter().find(|r| r["region"] == town).ok_or_else(|| anyhow!(tr!("Unknown municipality", "Unbekannte Gemeinde")))?;
            let hint = region["area_label"].as_str().map(str::to_string);
            Ok((erz_areas_of(town)?, hint))
        }
    }
}

/// The iCal subscription link for one address.
pub fn feed(db: &Db, p: &Provider, town: &str, street: &str, number: &str) -> Result<String> {
    match p.kind {
        Kind::Link => bail!(tr!("Paste the service's iCal link instead.", "Hier bitte den iCal-Link des Dienstes einfügen.")),
        Kind::Athos { .. } => {
            if town.trim().is_empty() || street.trim().is_empty() || number.trim().is_empty() {
                bail!(tr!("Town, street and house number, please.", "Ort, Straße und Hausnummer, bitte."));
            }
            athos_feed(p, town, street, number)
        }
        Kind::OpenErz => {
            if town.trim().is_empty() {
                bail!(tr!("Choose the municipality first.", "Erst die Gemeinde wählen."));
            }
            if !erz_regions(db)?.iter().any(|r| r["region"] == town) {
                bail!(tr!("Unknown municipality", "Unbekannte Gemeinde"));
            }
            let areas = erz_areas_of(town)?;
            if !areas.is_empty() && !areas.iter().any(|a| a.id == street) {
                bail!(tr!("Choose the collection area.", "Bitte das Sammelgebiet wählen."));
            }
            // a municipality with a single area takes none, whatever the form sent
            let url = erz_feed(town, if areas.is_empty() { "" } else { street });
            // the feed has to hold pickups, or the household would wait for nothing
            if !client().read(&url)?.contains("BEGIN:VEVENT") {
                bail!(tr!("OpenERZ has no pickups for this area yet", "OpenERZ hat für dieses Gebiet noch keine Abfuhrtermine"));
            }
            Ok(url)
        }
    }
}

// -- OpenERZ ---------------------------------------------------------------------------------

/// The regions with their names and hints, fetched once a day (OpenERZ is a volunteer
/// project: a search should not cost it several downloads of the whole list).
fn erz_regions(db: &Db) -> Result<Vec<Value>> {
    const KEY: &str = "openerz-regions";
    if super::stale(db, super::WEATHER, KEY, 24 * 3600, false) {
        let got = client().read(&format!("{OPENERZ}/regions.json")).and_then(|body| {
            let v: Value = serde_json::from_str(&body)?;
            let list = v["result"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| anyhow!(tr!("The provider's answer could not be read", "Antwort des Anbieters unverständlich")))?;
            Ok(serde_json::to_string(list)?)
        });
        super::note(db, super::WEATHER, KEY, &trh!("OpenERZ municipalities", "OpenERZ-Gemeinden"), got);
    }
    super::parsed(db, super::WEATHER, KEY).ok_or_else(|| anyhow!(tr!("OpenERZ cannot be reached right now.", "OpenERZ ist gerade nicht erreichbar.")))
}

fn erz_areas_of(region: &str) -> Result<Vec<Item>> {
    let v: Value = serde_json::from_str(&client().read(&format!("{OPENERZ}/parameter/areas?region={}", url_encode(region)))?)?;
    Ok(erz_areas(&v))
}

/// The municipalities with pickups from `today` on, "Aarau (AG)", by name.
fn erz_towns(regions: &[Value], today: &str) -> Vec<Item> {
    let mut out: Vec<Item> = regions
        .iter()
        .filter(|r| r["last_date"].as_str().is_none_or(|d| d >= today))
        .filter_map(|r| {
            let id = r["region"].as_str()?;
            let name = r["name"].as_str().unwrap_or(id);
            let label = match r["canton"].as_str() {
                // "Aesch (ZH)" names its canton already, "Aesch BL" too
                Some(c) if !c.is_empty() && !name.split([' ', '(', ')']).any(|w| w == c) => format!("{name} ({c})"),
                _ => name.to_string(),
            };
            Some(Item { id: id.to_string(), label })
        })
        .collect();
    out.sort_by_key(|i| i.label.to_lowercase());
    out
}

fn erz_areas(v: &Value) -> Vec<Item> {
    let mut out: Vec<Item> = v["result"].as_array().map(|a| a.iter().filter_map(|x| x["area"].as_str()).map(|s| Item::same(s.to_string())).collect()).unwrap_or_default();
    out.sort_by(|a, b| a.label.to_lowercase().cmp(&b.label.to_lowercase()).then(a.id.cmp(&b.id)));
    out.dedup();
    out
}

/// The calendar link; German titles, which `sources::waste_label` knows.
fn erz_feed(region: &str, area: &str) -> String {
    let mut url = format!("{OPENERZ}/calendar.ics?region={}&lang=de", url_encode(region));
    if !area.trim().is_empty() {
        url.push_str(&format!("&area={}", url_encode(area.trim())));
    }
    url
}

/// A query value, UTF-8 bytes percent-escaped (space as %20).
fn url_encode(s: &str) -> String {
    form_encode(s).replace('+', "%20")
}

// -- Athos (AWB Landkreis Karlsruhe) ---------------------------------------------------------

/// The provider answered, but not in the way this is written for: its page has changed.
#[derive(Debug)]
struct Unread(String);
impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Unread {}

fn state_of(e: &anyhow::Error) -> crate::source_check::State {
    use crate::source_check::State;
    if e.is::<Unread>() { State::Changed } else { State::Unreachable }
}

/// One pass through the form: the start page's hidden fields carry the session.
struct Form {
    /// One client for the whole pass: one time budget.
    c: super::registry::Client,
    base: &'static str,
    hidden: Vec<(String, String)>,
}

impl Form {
    fn open(p: &Provider) -> Result<Form> {
        let Kind::Athos { base } = p.kind else { bail!(tr!("Unknown provider", "Unbekannter Anbieter")) };
        let c = client();
        let html = c.read(&format!("{base}?SubmitAction=wasteDisposalServices&InFrameMode=TRUE"))?;
        let mut hidden = vec![];
        for tag in html.split("<INPUT").skip(1) {
            let tag = tag.split('>').next().unwrap_or("");
            if !tag.to_uppercase().contains("TYPE=\"HIDDEN\"") {
                continue;
            }
            let attr = |k: &str| tag.split(&format!("{k}=\"")).nth(1).and_then(|s| s.split('"').next()).unwrap_or("").to_string();
            let name = attr("NAME");
            if !name.is_empty() && !["SubmitAction", "Ajax", "AjaxOnPage"].contains(&name.as_str()) {
                hidden.push((name, attr("VALUE")));
            }
        }
        if !hidden.iter().any(|(k, _)| k == "SessionId") {
            bail!(Unread(tr!("The provider's form looks different than expected", "Das Formular des Anbieters sieht anders aus als erwartet")));
        }
        Ok(Form { c, base, hidden })
    }

    /// The Ajax events go as text/plain the way the page's script sends them (only & and =
    /// escaped); the final form post is proper form encoding.
    fn body(&self, action: &str, ajax: bool, fields: &[(&str, &str)]) -> String {
        let enc = |s: &str| if ajax { s.replace('&', "%26").replace('=', "%3D") } else { form_encode(s) };
        let mut parts: Vec<String> = self.hidden.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
        parts.push(format!("SubmitAction={action}"));
        parts.push(format!("Ajax={}", if ajax { "TRUE" } else { "false" }));
        parts.push("AjaxOnPage=false".into());
        parts.extend(fields.iter().map(|(k, v)| format!("{k}={}", enc(v))));
        parts.join("&")
    }

    /// An Ajax event of the page; returns the JSON the page would fill its fields from.
    fn event(&self, action: &str, fields: &[(&str, &str)]) -> Result<serde_json::Value> {
        let mut resp = self
            .c
            .post(self.base)?
            .header("Content-Type", "text/plain; charset=UTF-8")
            .send(self.body(action, true, fields).as_bytes())
            .map_err(|e| anyhow!(super::guard::explain(&e)))?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            bail!(tr!("HTTP {status} from the provider", "HTTP {status} vom Anbieter"));
        }
        let body = resp.body_mut().read_to_string()?;
        serde_json::from_str(&body).map_err(|e| Unread(e.to_string()).into())
    }

    /// The items the page offers for a select after an event.
    fn items(&self, action: &str, fields: &[(&str, &str)], select: &str) -> Result<Vec<String>> {
        let v = self.event(action, fields)?;
        let values = v["Response"]["values"].as_array().ok_or_else(|| Unread(tr!("The provider's answer could not be read", "Antwort des Anbieters unverständlich")))?;
        let field = values.iter().find(|f| f["name"] == select).ok_or_else(|| Unread(tr!("The provider's answer lacks {select}", "Antwort des Anbieters ohne {select}")))?;
        Ok(field["items"]
            .as_array()
            .map(|a| a.iter().filter_map(|i| i["item"].as_str()).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default())
    }
}

fn athos_towns(p: &Provider) -> Result<Vec<String>> {
    Form::open(p)?.items("Placeholder", &[("Ort", ""), ("Strasse", ""), ("Hausnummer", ""), ("Hausnummerzusatz", "")], "Ort")
}

fn athos_streets(p: &Provider, town: &str) -> Result<Vec<String>> {
    Form::open(p)?.items("CITYCHANGED", &[("Ort", town), ("Strasse", ""), ("Hausnummer", ""), ("Hausnummerzusatz", "")], "Strasse")
}

/// The iCal subscription link for one address, from the form's result page.
fn athos_feed(p: &Provider, town: &str, street: &str, number: &str) -> Result<String> {
    let form = Form::open(p)?;
    // the page checks the street against the list it offered for the town, so that first
    form.event("CITYCHANGED", &[("Ort", town), ("Strasse", ""), ("Hausnummer", ""), ("Hausnummerzusatz", "")])?;
    let (number, suffix) = split_number(number);
    let year = chrono::Utc::now().format("%Y").to_string();
    let fields = [
        ("Zeitraum", format!("Jahresübersicht {year}")),
        ("Ort", town.to_string()),
        ("Strasse", street.to_string()),
        ("Hausnummer", number),
        ("Hausnummerzusatz", suffix),
    ];
    let fields: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let mut resp = form
        .c
        .post(form.base)?
        .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
        .send(form.body("forward", false, &fields).as_bytes())
        .map_err(|e| anyhow!(super::guard::explain(&e)))?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        bail!(tr!("HTTP {status} from the provider", "HTTP {status} vom Anbieter"));
    }
    let html = resp.body_mut().read_to_string()?;
    let marker = "WasteManagementServiceServlet?ApplicationName=Calendar";
    if let Some(i) = html.find(marker) {
        let rest = &html[i..];
        let end = rest.find(|c| c == '"' || c == '<' || c == '\'').unwrap_or(rest.len());
        let path = rest[..end].replace("&amp;", "&");
        let dir = form.base.rsplit_once('/').map(|(d, _)| d).unwrap_or(form.base);
        return Ok(format!("{dir}/{path}"));
    }
    // the page's own complaint, if it has one ("An der angegebenen Adresse sind keine Behälter angemeldet…")
    let note = html
        .split("Hinweise und Fehlermeldungen")
        .nth(1)
        .map(|s| entities(&strip_tags(s)).split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|s| s.split("Bestimmen Sie").next().unwrap_or("").trim().chars().take(200).collect::<String>())
        .filter(|s| !s.is_empty());
    bail!("{}", note.unwrap_or_else(|| tr!("There is no collection calendar for this address", "Für diese Adresse gibt es keinen Abfuhrkalender")))
}

/// "12 a" → ("12", "a"); "12a" → ("12", "a"); "11" → ("11", "").
fn split_number(s: &str) -> (String, String) {
    let s = s.trim();
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    let rest = s[digits.len()..].trim().to_string();
    (digits, rest)
}

/// application/x-www-form-urlencoded, UTF-8 bytes percent-escaped, space as +.
fn form_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The few HTML entities the provider's messages use.
fn entities(s: &str) -> String {
    let pairs = [("&auml;", "ä"), ("&ouml;", "ö"), ("&uuml;", "ü"), ("&Auml;", "Ä"), ("&Ouml;", "Ö"), ("&Uuml;", "Ü"), ("&szlig;", "ß"), ("&nbsp;", " "), ("&amp;", "&")];
    pairs.iter().fold(s.to_string(), |acc, (e, c)| acc.replace(e, c))
}

fn strip_tags(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_changed_form_is_told_from_an_outage() {
        use crate::source_check::State;
        assert_eq!(super::state_of(&super::Unread("x".into()).into()), State::Changed);
        assert_eq!(super::state_of(&anyhow::anyhow!("HTTP 503")), State::Unreachable);
    }

    use super::*;

    #[test]
    fn form_encoding_and_entities() {
        assert_eq!(form_encode("Jahresübersicht 2026"), "Jahres%C3%BCbersicht+2026");
        assert_eq!(form_encode("Bad Schönborn"), "Bad+Sch%C3%B6nborn");
        assert_eq!(entities("Bitte w&auml;hlen Sie &amp; mehr"), "Bitte wählen Sie & mehr");
    }

    /// The searches reach their providers' hosts and nothing else.
    #[test]
    fn searches_stay_on_the_providers_hosts() {
        let host = |url: &str| url.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or_default().to_string();
        let mut want: Vec<String> = PROVIDERS.iter().filter_map(|p| if let Kind::Athos { base } = p.kind { Some(host(base)) } else { None }).collect();
        want.push(host(OPENERZ));
        want.sort();
        let mut have: Vec<String> = HOSTS.iter().map(|h| h.to_string()).collect();
        have.sort();
        assert_eq!(want, have);
    }

    #[test]
    fn house_numbers_split() {
        assert_eq!(split_number("11"), ("11".into(), "".into()));
        assert_eq!(split_number("12 a"), ("12".into(), "a".into()));
        assert_eq!(split_number(" 6B "), ("6".into(), "B".into()));
    }

    #[test]
    fn openerz_towns_areas_and_feed() {
        let regions = vec![
            json!({"region": "zurich", "name": "Zürich", "canton": "ZH", "last_date": "2027-12-31"}),
            json!({"region": "aarau", "name": "Aarau", "canton": "AG", "last_date": "2027-12-30"}),
            json!({"region": "gone", "name": "Altdorf", "canton": "UR", "last_date": "2026-06-30"}),
            json!({"region": "aesch-zh", "name": "Aesch (ZH)", "canton": "ZH", "last_date": "2027-12-31"}),
            json!({"region": "aesch-bl", "name": "Aesch BL", "canton": "BL"}),
        ];
        let towns = erz_towns(&regions, "2026-12-24");
        assert_eq!(towns.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["Aarau (AG)", "Aesch (ZH)", "Aesch BL", "Zürich (ZH)"]);
        assert_eq!(towns[3].id, "zurich");
        let areas = erz_areas(&json!({"result": [{"region": "aarau", "area": "süd"}, {"region": "aarau", "area": "nord"}, {"region": "aarau", "area": "süd"}]}));
        assert_eq!(areas, [Item::same("nord".into()), Item::same("süd".into())]);
        assert_eq!(erz_feed("aarau", "süd"), "https://openerz.metaodi.ch/api/calendar.ics?region=aarau&lang=de&area=s%C3%BCd");
        assert_eq!(erz_feed("chur", "Allemannweg 1 - 7"), "https://openerz.metaodi.ch/api/calendar.ics?region=chur&lang=de&area=Allemannweg%201%20-%207");
        assert_eq!(erz_feed("adligenswil", ""), "https://openerz.metaodi.ch/api/calendar.ics?region=adligenswil&lang=de");
    }

    #[test]
    fn providers_say_what_they_ask_for() {
        let l = list();
        assert_eq!(l[0]["id"], "link");
        assert_eq!(l[0]["search"], false);
        assert_eq!(l.iter().find(|p| p["id"] == "awb-ka").unwrap()["number"], true);
        assert_eq!(l.iter().find(|p| p["id"] == "openerz").unwrap()["number"], false);
        let dir = std::env::temp_dir().join(format!("rahmen-waste-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        assert!(feed(&db, provider("link").unwrap(), "", "", "").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// The providers through the Client: `cargo test --release live_waste -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_waste() {
        let dir = std::env::temp_dir().join(format!("rahmen-waste-live-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let awb = provider("awb-ka").unwrap();
        let towns = towns(&db, awb).unwrap();
        let (streets, _) = streets(&db, awb, &towns[0].id).unwrap();
        println!("AWB: {} towns, {} streets in the first", towns.len(), streets.len());
        // the final form post: a link, or the provider's own words for an address without bins
        match feed(&db, awb, &towns[0].id, &streets[0].id, "1") {
            Ok(url) => println!("AWB feed host: {}", super::super::host_of(&url)),
            Err(e) => println!("AWB says: {e}"),
        }
        let erz = provider("openerz").unwrap();
        let towns = super::towns(&db, erz).unwrap();
        println!("OpenERZ: {} municipalities", towns.len());
        let area = super::streets(&db, erz, "zurich").unwrap().0.first().map(|a| a.id.clone()).unwrap_or_default();
        let url = feed(&db, erz, "zurich", &area, "").unwrap();
        let ics = super::super::ical::fetch(&url).unwrap();
        println!("OpenERZ feed: {} bytes", ics.len());
        // a public Google calendar: its address redirects within Google
        let google = "https://calendar.google.com/calendar/ical/de.german%23holiday%40group.v.calendar.google.com/public/basic.ics";
        println!("Google: {} bytes", super::super::ical::fetch(google).unwrap().len());
        let _ = std::fs::remove_dir_all(dir);
    }
}
