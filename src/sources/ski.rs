//! The snow report of a ski resort from bergfex (bergfex.at, .com, .de, .ch, …): snow depth
//! on the mountain and in the valley, fresh snow, open lifts and slopes. The page is plain
//! HTML with `<dt>` / `<dd>` pairs; nothing is signed or versioned, so every field is optional.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use crate::i18n::Lang;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Snow {
    /// The resort as bergfex names it: "Sölden".
    pub name: String,
    /// When the report was made, as written: "Heute, 15:10".
    pub at: String,
    pub mountain_cm: Option<u32>,
    pub valley_cm: Option<u32>,
    pub fresh_cm: Option<u32>,
    /// "Pulver", "griffig", …
    pub condition: Option<String>,
    pub last_snow: Option<String>,
    /// open and total
    pub lifts: Option<(u32, u32)>,
    /// open and total kilometres
    pub slopes_km: Option<(u32, u32)>,
    /// "täglich", "geschlossen", "Saisonende", …
    pub operation: Option<String>,
}

impl Snow {
    /// One sentence for the status list and the test button.
    pub fn summary(&self, l: Lang) -> String {
        let mut p = vec![];
        if let Some(m) = self.mountain_cm {
            p.push(match self.fresh_cm {
                Some(n) if n > 0 => tr_in!(l, "top {m} cm ({n} fresh)", "Berg {m} cm (neu {n})"),
                _ => tr_in!(l, "top {m} cm", "Berg {m} cm"),
            });
        }
        if let Some(v) = self.valley_cm {
            p.push(tr_in!(l, "base {v} cm", "Tal {v} cm"));
        }
        if let Some(c) = &self.condition {
            p.push(c.clone());
        }
        if let Some((o, t)) = self.lifts {
            p.push(tr_in!(l, "lifts {o} of {t}", "Lifte {o} von {t}"));
        }
        if let Some((o, t)) = self.slopes_km {
            p.push(tr_in!(l, "slopes {o} of {t} km", "Pisten {o} von {t} km"));
        }
        if let Some(op) = &self.operation {
            if self.lifts.is_none() {
                p.push(tr_in!(l, "operation {op}", "Betrieb {op}"));
            }
        }
        let when = if self.at.is_empty() { String::new() } else { format!(", {}", self.at) };
        format!("{}{}: {}", self.name, when, p.join(", "))
    }

    /// The short line under the second place in the weather tile, or nothing worth a line.
    pub fn line(&self, l: Lang) -> Option<String> {
        let mut p = vec![];
        if let Some(m) = self.mountain_cm {
            p.push(tr_in!(l, "{m} cm top", "{m} cm Berg"));
        }
        if let Some(v) = self.valley_cm {
            p.push(tr_in!(l, "{v} cm base", "{v} cm Tal"));
        }
        if let Some(n) = self.fresh_cm.filter(|n| *n > 0) {
            p.push(tr_in!(l, "{n} cm fresh", "neu {n} cm"));
        }
        // bergfex's own words for the resort's operation
        let closed = self.operation.as_deref().is_some_and(|o| o.contains("geschlossen") || o.contains("Saisonende"));
        match self.lifts {
            Some((0, _)) => p.push(tr_in!(l, "lifts closed", "Lifte geschlossen")),
            Some((o, t)) => p.push(tr_in!(l, "lifts {o}/{t}", "Lifte {o}/{t}")),
            None if closed => p.push(tr_in!(l, "closed", "geschlossen")),
            None => {}
        }
        if p.is_empty() {
            None
        } else {
            Some(p.join(" · "))
        }
    }
}

/// bergfex's own hosts. The server fetches a resort's address, and an address can come from
/// an agent (`settings_set`): nothing but exactly these, so not "www.bergfex.evil.example",
/// no port and no user part.
pub const HOSTS: &[&str] = &["www.bergfex.at", "www.bergfex.de", "www.bergfex.ch", "www.bergfex.it", "www.bergfex.com", "www.bergfex.fr", "www.bergfex.es"];

/// Whether this is an address on bergfex itself.
pub fn allowed(url: &str) -> bool {
    url.strip_prefix("https://").is_some_and(|rest| HOSTS.contains(&rest.split(['/', '?', '#']).next().unwrap_or_default()))
}

/// Loads and reads the report behind a bergfex snow-report address.
pub fn fetch(c: &super::registry::Client, url: &str) -> Result<Snow> {
    let url = url.trim();
    if !allowed(url) {
        return Err(anyhow!(tr!("Please give the link to the bergfex snow report, e.g. https://www.bergfex.at/soelden/schneebericht/", "Bitte den Link zum bergfex-Schneebericht angeben, etwa https://www.bergfex.at/soelden/schneebericht/")));
    }
    let body = get_patient(c, url)?;
    parse(&body).ok_or_else(|| anyhow!(tr!("This page holds no snow report. Use the resort's “Schneebericht” page on bergfex.", "Auf dieser Seite steht kein Schneebericht. Gemeint ist die Seite „Schneebericht“ des Skigebiets bei bergfex.")))
}

/// bergfex sits behind Cloudflare, which now and then turns a request away (403) – more often
/// from some machines than others (a Raspberry Pi more than the PC). A second and third try a
/// few seconds later mostly get through.
fn get_patient(c: &super::registry::Client, url: &str) -> Result<String> {
    let mut last = None;
    for wait in [0u64, 4, 12] {
        std::thread::sleep(std::time::Duration::from_secs(wait));
        match c.read(url) {
            Ok(b) => return Ok(b),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}

/// Whether bergfex can still be read: one large resort's report and the list of resorts.
pub fn look() -> crate::source_check::Look {
    use crate::source_check::State;
    let page = |url: &str| get_patient(&super::registry::Client::fixed(HOSTS), url).map_err(|e| (State::Unreachable, format!("{url}: {e:#}")));
    let url = "https://www.bergfex.at/soelden/schneebericht/";
    if parse(&page(url)?).is_none() {
        return Err((State::Changed, format!("{url}: no snow report")));
    }
    let (country, url) = INDEX[0];
    let n = index_links(&page(url)?, "https://www.bergfex.at", country).len();
    if n < 20 {
        return Err((State::Changed, format!("{url}: only {n} resorts")));
    }
    Ok(())
}

/// Reads the report out of the page; None when the page is not a snow report.
pub fn parse(html: &str) -> Option<Snow> {
    let pairs = dt_dd(html);
    if !pairs.iter().any(|(k, _)| k.starts_with("Berg") || k.starts_with("Offene Lifte")) {
        return None;
    }
    let mut s = Snow { name: title_name(html), at: report_time(html), ..Default::default() };
    let mut slopes_done = false;
    for (k, v) in &pairs {
        let given = v != "keine Meldung" && v != "-" && !v.is_empty();
        match k.as_str() {
            "Berg" => {
                s.mountain_cm = first_int(v);
                s.fresh_cm = v.split("neu:").nth(1).and_then(first_int);
            }
            "Tal" => s.valley_cm = first_int(v),
            "Schneezustand" if given => s.condition = Some(v.clone()),
            k if k.starts_with("Letzter Schneefall") && given => s.last_snow = Some(v.clone()),
            "Offene Lifte" => s.lifts = pair(v),
            "Offene Pisten" if !slopes_done => {
                s.slopes_km = pair(v);
                slopes_done = true;
            }
            "Betrieb" if given => s.operation = Some(v.clone()),
            _ => {}
        }
    }
    Some(s)
}

/// Every `<dt>` with the `<dd>` right after it, as plain text.
fn dt_dd(html: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = html;
    while let Some(i) = rest.find("<dt") {
        rest = &rest[i..];
        let Some(dt_end) = rest.find("</dt>") else { break };
        let dt = text(&rest[..dt_end]);
        rest = &rest[dt_end + 5..];
        let Some(j) = rest.find("<dd") else { break };
        // a dd belongs to this dt only when no other dt comes first
        if rest[..j].contains("<dt") {
            continue;
        }
        let Some(dd_end) = rest[j..].find("</dd>") else { break };
        let dd = text(&rest[j..j + dd_end]);
        rest = &rest[j + dd_end + 5..];
        out.push((dt, dd));
    }
    out
}

/// "BERGFEX: Schneebericht Sölden: Schneehöhe …" → "Sölden"
fn title_name(html: &str) -> String {
    let t = html.split("<title>").nth(1).and_then(|r| r.split("</title>").next()).unwrap_or("");
    let t = text(t);
    t.split("Schneebericht ").nth(1).and_then(|r| r.split(':').next()).unwrap_or("").trim().to_string()
}

/// The report's own time stamp, as the page shows it under the headline.
fn report_time(html: &str) -> String {
    // the first such cell that holds a clock time; others carry headings
    html.split("desktop-hidden\">")
        .skip(1)
        .filter_map(|r| r.split("</dd>").next())
        .map(text)
        .find(|t| t.contains(':') && t.chars().any(|c| c.is_ascii_digit()))
        .unwrap_or_default()
}

/// Tags out, a few entities decoded, whitespace collapsed. The inner text of a dt loses its
/// grey annotation ("(Piste, 3.000m)") so the keys compare cleanly.
fn text(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    let mut paren = 0;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if tag => {}
            '(' => paren += 1,
            ')' if paren > 0 => paren -= 1,
            _ if paren > 0 => {}
            _ => out.push(c),
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&amp;", "&").replace("&ouml;", "ö").replace("&uuml;", "ü").replace("&auml;", "ä").replace("&szlig;", "ß");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_int(s: &str) -> Option<u32> {
    let digits: String = s.trim_start_matches(|c: char| !c.is_ascii_digit()).chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    digits.replace('.', "").parse().ok()
}

/// "28 von 31" or "134 km von 144 km" → (28, 31) / (134, 144)
fn pair(s: &str) -> Option<(u32, u32)> {
    let (a, b) = s.split_once(" von ")?;
    Some((first_int(a)?, first_int(b)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><head><title>BERGFEX: Schneebericht S&ouml;lden: Schneeh&ouml;he S&ouml;lden - Schneeh&ouml;hen - Schneewerte</title></head>
<body><h1>Schneebericht Sölden</h1><dl><dt class="mobile">Stand</dt><dd class="desktop-hidden">Heute, 15:10</dd>
<dt class="big">Berg <span class="less-important">(Piste, 3.000m)</span>
</dt><dd class="big">
130 cm<div class="default-size">neu: 15 cm</div></dd>
<dt class="big">
Tal
<span class="less-important">
(Piste, 1.377m)</span></dt>
<dd class="big">20 cm</dd>
<dt>Schneezustand</dt><dd>
Pulver</dd>
<dt>Letzter Schneefall Region</dt><dd>Heute</dd>
<dt>Lawinenwarnstufe</dt><dd>keine Meldung<br><a href="x">Lawinenwarndienst</a></dd></dl>
<h2>Pisten und Lifte</h2><dl class="dl-horizontal dt-large">
<dt>Betrieb</dt><dd>täglich</dd><dt>Pistenzustand</dt><dd>keine Meldung</dd>
<dt>Offene Lifte</dt><dd class="big">28  <span class="default-size">von 31</span><div title="Offene Lifte" class="status100"><div class="index" style="width: 90%;"></div></div></dd>
<dt>Offene Pisten</dt><dd class="big">
134 km
<span class="default-size">von 144
km</span></dd>
<dd class="big">
41
<span class="default-size">von 58</span></dd>
<dt>Talabfahrt</dt><dd>fahrbar</dd></dl></body></html>"#;

    #[test]
    fn reads_the_report() {
        let s = parse(PAGE).unwrap();
        assert_eq!(s.name, "Sölden");
        assert_eq!(s.at, "Heute, 15:10");
        assert_eq!((s.mountain_cm, s.valley_cm, s.fresh_cm), (Some(130), Some(20), Some(15)));
        assert_eq!(s.condition.as_deref(), Some("Pulver"));
        assert_eq!(s.last_snow.as_deref(), Some("Heute"));
        assert_eq!(s.lifts, Some((28, 31)));
        assert_eq!(s.slopes_km, Some((134, 144)));
        assert_eq!(s.operation.as_deref(), Some("täglich"));
        assert_eq!(s.line(Lang::De).unwrap(), "130 cm Berg · 20 cm Tal · neu 15 cm · Lifte 28/31");
        assert_eq!(s.line(Lang::En).unwrap(), "130 cm top · 20 cm base · 15 cm fresh · lifts 28/31");
        assert_eq!(s.summary(Lang::De), "Sölden, Heute, 15:10: Berg 130 cm (neu 15), Tal 20 cm, Pulver, Lifte 28 von 31, Pisten 134 von 144 km");
        assert_eq!(s.summary(Lang::En), "Sölden, Heute, 15:10: top 130 cm (15 fresh), base 20 cm, Pulver, lifts 28 of 31, slopes 134 of 144 km");
    }

    #[test]
    fn closed_resort_and_no_report() {
        let s = Snow { name: "Stuhleck".into(), lifts: Some((0, 12)), mountain_cm: Some(40), ..Default::default() };
        assert_eq!(s.line(Lang::De).unwrap(), "40 cm Berg · Lifte geschlossen");
        assert_eq!(s.line(Lang::En).unwrap(), "40 cm top · lifts closed");
        let s = Snow { operation: Some("Saisonende".into()), ..Default::default() };
        assert_eq!(s.line(Lang::De).unwrap(), "geschlossen");
        assert!(Snow::default().line(Lang::De).is_none());
        assert!(parse("<html><title>bergfex</title><dl><dt>Wetter</dt><dd>schön</dd></dl></html>").is_none());
    }
}

#[cfg(test)]
mod live_tests {
    /// Runs against a saved copy of a real page: `cargo test real_page -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_page() {
        let p = "C:/Users/user/AppData/Local/Temp/claude/s/174077666553/scratchpad/bergfex/soelden_ureq.html";
        let html = std::fs::read_to_string(p).unwrap();
        let s = super::parse(&html).unwrap();
        println!("SNOW {} | {}", s.summary(crate::i18n::Lang::De), s.line(crate::i18n::Lang::De).unwrap_or_default());
    }
}

// -- finding a resort --------------------------------------------------------------------

/// One entry of bergfex's resort index.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Resort {
    pub name: String,
    /// The snow report's address: "https://www.bergfex.at/soelden/schneebericht/"
    pub url: String,
    pub country: String,
}

/// The country pages that list every resort with a snow report. Each is one request.
pub const INDEX: &[(&str, &str)] = &[
    ("Österreich", "https://www.bergfex.at/oesterreich/schneebericht/"),
    ("Deutschland", "https://www.bergfex.de/deutschland/schneebericht/"),
    ("Schweiz", "https://www.bergfex.ch/schweiz/schneebericht/"),
    ("Südtirol", "https://www.bergfex.it/suedtirol/schneebericht/"),
    ("Italien", "https://www.bergfex.it/italien/schneebericht/"),
    ("Frankreich", "https://www.bergfex.at/frankreich/schneebericht/"),
    ("Liechtenstein", "https://www.bergfex.at/liechtenstein/schneebericht/"),
    ("Spanien", "https://www.bergfex.at/spanien/schneebericht/"),
];

/// A country of `INDEX` (its German name, as stored in the index) in the given language.
pub fn country_name(de: &str, l: Lang) -> String {
    let en = match de {
        "Österreich" => "Austria",
        "Deutschland" => "Germany",
        "Schweiz" => "Switzerland",
        "Südtirol" => "South Tyrol",
        "Italien" => "Italy",
        "Frankreich" => "France",
        "Spanien" => "Spain",
        other => other,
    };
    match l {
        Lang::De => de.to_string(),
        Lang::En => en.to_string(),
    }
}

/// Loads the whole index: every country page that answers. Slow (a dozen requests), so the
/// caller keeps the result for a day.
pub fn index() -> Vec<Resort> {
    let mut out: Vec<Resort> = vec![];
    for (country, url) in INDEX {
        // a client per page: each has its own time budget
        if let Ok(body) = get_patient(&super::registry::Client::fixed(HOSTS), url) {
            let base = url.split('/').take(3).collect::<Vec<_>>().join("/");
            for r in index_links(&body, &base, country) {
                if !out.iter().any(|o| o.url == r.url) {
                    out.push(r);
                }
            }
        }
    }
    out
}

/// The resort links of one country page: `<a href="/soelden/schneebericht/">Sölden</a>`.
/// The page's own link and region pages carry other texts and drop out.
pub fn index_links(html: &str, base: &str, country: &str) -> Vec<Resort> {
    let mut out = vec![];
    for part in html.split("<a ").skip(1) {
        let Some(href) = part.split_once("href=\"").and_then(|(_, r)| r.split('"').next()) else { continue };
        let Some(slug) = href.strip_prefix('/').and_then(|h| h.strip_suffix("/schneebericht/")) else { continue };
        if slug.contains('/') || slug.is_empty() {
            continue;
        }
        let Some(inner) = part.split_once('>').map(|(_, r)| r) else { continue };
        let name = text(inner.split("</a>").next().unwrap_or(""));
        if name.is_empty() || name == "Schneeberichte" || name.starts_with("Schneebericht") {
            continue;
        }
        let url = format!("{base}/{slug}/schneebericht/");
        if !out.iter().any(|r: &Resort| r.url == url) {
            out.push(Resort { name, url, country: country.to_string() });
        }
    }
    out
}

/// Case- and umlaut-insensitive: "soelden" finds "Sölden", "st anton" finds "St. Anton".
pub fn fold(s: &str) -> String {
    s.to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss")
        .replace(['.', '-', '/', ','], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The resorts whose name holds every word of the query, best matches first.
pub fn search<'a>(index: &'a [Resort], q: &str) -> Vec<&'a Resort> {
    let q = fold(q);
    let words: Vec<&str> = q.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return vec![];
    }
    let mut hits: Vec<(usize, &Resort)> = index
        .iter()
        .filter_map(|r| {
            let n = fold(&r.name);
            if words.iter().all(|w| n.contains(w)) {
                // a name that starts with the query ranks first, then shorter names
                Some((if n.starts_with(&q) { 0 } else { 1000 } + n.len(), r))
            } else {
                None
            }
        })
        .collect();
    hits.sort_by_key(|(k, _)| *k);
    hits.into_iter().map(|(_, r)| r).take(12).collect()
}

#[cfg(test)]
mod index_tests {
    use super::*;

    #[test]
    fn index_links_keep_resorts_only() {
        let html = r#"<a href="/oesterreich/schneebericht/" class="x">Schneeberichte</a>
<tr><td><a href="/achensee/schneebericht/">Achensee</a></td></tr>
<a href="/tirol/wetter/">Tirol</a><a href="/soelden/schneebericht/"><b>S&ouml;lden</b></a>
<a href="/soelden/schneebericht/">Sölden</a>"#;
        assert!(allowed("https://www.bergfex.at/soelden/schneebericht/") && allowed("https://www.bergfex.ch"));
        for no in [
            "https://www.bergfex.evil.example/x",
            "https://www.bergfex.127.0.0.1.nip.io:8765/api/x",
            "https://www.bergfex.at:8765/x",
            "https://user@www.bergfex.at/x",
            "https://www.bergfex.at@evil.example/x",
            "http://www.bergfex.at/x",
            "https://WWW.bergfex.at.evil.example",
            "https://bergfex.at.example/",
        ] {
            assert!(!allowed(no), "{no}");
        }
        assert!(INDEX.iter().all(|(_, u)| allowed(u)));
        let r = index_links(html, "https://www.bergfex.at", "Österreich");
        assert_eq!(r.len(), 2);
        assert_eq!(r[1].name, "Sölden");
        assert_eq!(r[1].url, "https://www.bergfex.at/soelden/schneebericht/");
    }

    #[test]
    fn search_ignores_case_and_umlauts() {
        let idx = vec![
            Resort { name: "Sölden".into(), url: "u1".into(), country: "Österreich".into() },
            Resort { name: "St. Anton am Arlberg".into(), url: "u2".into(), country: "Österreich".into() },
            Resort { name: "Stuhleck - Spital am Semmering".into(), url: "u3".into(), country: "Österreich".into() },
        ];
        assert_eq!(search(&idx, "soelden")[0].url, "u1");
        assert_eq!(search(&idx, "st anton")[0].url, "u2");
        assert_eq!(search(&idx, "Semmering")[0].url, "u3");
        assert!(search(&idx, "   ").is_empty());
        assert!(search(&idx, "zermatt").is_empty());
    }
}

#[cfg(test)]
mod live_index_tests {
    /// `cargo test live_index -- --ignored --nocapture`: how many resorts each country page gives.
    #[test]
    #[ignore]
    fn live_index() {
        for (country, url) in super::INDEX {
            let n = match super::super::registry::Client::fixed(super::HOSTS).read(url) {
                Ok(b) => super::index_links(&b, &url.split('/').take(3).collect::<Vec<_>>().join("/"), country).len().to_string(),
                Err(e) => format!("ERR {e}"),
            };
            println!("INDEX {country}: {n}");
        }
    }
}
