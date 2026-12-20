//! The snow report of a ski resort from bergfex (bergfex.at, .com, .de, .ch, …): snow depth
//! on the mountain and in the valley, fresh snow, open lifts and slopes. The page is plain
//! HTML with `<dt>` / `<dd>` pairs; nothing is signed or versioned, so every field is optional.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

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
    pub fn summary(&self) -> String {
        let mut p = vec![];
        if let Some(m) = self.mountain_cm {
            p.push(match self.fresh_cm {
                Some(n) if n > 0 => format!("Berg {m} cm (neu {n})"),
                _ => format!("Berg {m} cm"),
            });
        }
        if let Some(v) = self.valley_cm {
            p.push(format!("Tal {v} cm"));
        }
        if let Some(c) = &self.condition {
            p.push(c.clone());
        }
        if let Some((o, t)) = self.lifts {
            p.push(format!("Lifte {o} von {t}"));
        }
        if let Some((o, t)) = self.slopes_km {
            p.push(format!("Pisten {o} von {t} km"));
        }
        if let Some(op) = &self.operation {
            if self.lifts.is_none() {
                p.push(format!("Betrieb {op}"));
            }
        }
        let when = if self.at.is_empty() { String::new() } else { format!(", {}", self.at) };
        format!("{}{}: {}", self.name, when, p.join(", "))
    }

    /// The short line under the second place in the weather tile, or nothing worth a line.
    pub fn line(&self) -> Option<String> {
        let mut p = vec![];
        if let Some(m) = self.mountain_cm {
            p.push(format!("{m} cm Berg"));
        }
        if let Some(v) = self.valley_cm {
            p.push(format!("{v} cm Tal"));
        }
        if let Some(n) = self.fresh_cm.filter(|n| *n > 0) {
            p.push(format!("neu {n} cm"));
        }
        let closed = self.operation.as_deref().is_some_and(|o| o.contains("geschlossen") || o.contains("Saisonende"));
        match self.lifts {
            Some((0, _)) => p.push("Lifte geschlossen".into()),
            Some((o, t)) => p.push(format!("Lifte {o}/{t}")),
            None if closed => p.push("geschlossen".into()),
            None => {}
        }
        if p.is_empty() {
            None
        } else {
            Some(p.join(" · "))
        }
    }
}

/// Loads and reads the report behind a bergfex snow-report address.
pub fn fetch(url: &str) -> Result<Snow> {
    let url = url.trim();
    if !url.starts_with("https://") || !url.contains("bergfex.") {
        return Err(anyhow!("Bitte den Link zum bergfex-Schneebericht angeben, etwa https://www.bergfex.at/soelden/schneebericht/"));
    }
    let body = super::get(url)?;
    parse(&body).ok_or_else(|| anyhow!("Auf dieser Seite steht kein Schneebericht. Gemeint ist die Seite „Schneebericht“ des Skigebiets bei bergfex."))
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
        assert_eq!(s.line().unwrap(), "130 cm Berg · 20 cm Tal · neu 15 cm · Lifte 28/31");
        assert_eq!(s.summary(), "Sölden, Heute, 15:10: Berg 130 cm (neu 15), Tal 20 cm, Pulver, Lifte 28 von 31, Pisten 134 von 144 km");
    }

    #[test]
    fn closed_resort_and_no_report() {
        let s = Snow { name: "Stuhleck".into(), lifts: Some((0, 12)), mountain_cm: Some(40), ..Default::default() };
        assert_eq!(s.line().unwrap(), "40 cm Berg · Lifte geschlossen");
        let s = Snow { operation: Some("Saisonende".into()), ..Default::default() };
        assert_eq!(s.line().unwrap(), "geschlossen");
        assert!(Snow::default().line().is_none());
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
        println!("SNOW {} | {}", s.summary(), s.line().unwrap_or_default());
    }
}
