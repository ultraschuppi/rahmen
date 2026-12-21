//! Finding a waste collection calendar by address. Many German counties run the same
//! "WasteManagement" web application (Athos); its address form ends in an iCal subscription
//! link per address, which rahmen then reads like any other calendar. One provider so far,
//! the AWB Landkreis Karlsruhe; another is one `Provider` line.

use anyhow::{anyhow, bail, Result};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// The servlet behind the address form.
    #[serde(skip)]
    pub base: &'static str,
}

pub const PROVIDERS: &[Provider] = &[Provider {
    id: "awb-ka",
    name: "AWB Landkreis Karlsruhe",
    base: "https://waste.awb-landkreis-karlsruhe.de/WasteManagementKarlsruheHaushalteBlank/WasteManagementServlet",
}];

pub fn provider(id: &str) -> Result<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id).ok_or_else(|| anyhow!(tr!("Unknown provider", "Unbekannter Anbieter")))
}

/// One pass through the form: the start page's hidden fields carry the session.
struct Form {
    base: &'static str,
    hidden: Vec<(String, String)>,
}

impl Form {
    fn open(p: &Provider) -> Result<Form> {
        let html = super::get(&format!("{}?SubmitAction=wasteDisposalServices&InFrameMode=TRUE", p.base))?;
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
            bail!(tr!("The provider's form looks different than expected", "Das Formular des Anbieters sieht anders aus als erwartet"));
        }
        Ok(Form { base: p.base, hidden })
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
        let mut resp = super::agent()
            .post(self.base)
            .header("Content-Type", "text/plain; charset=UTF-8")
            .send(self.body(action, true, fields).as_bytes())?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            bail!(tr!("HTTP {status} from the provider", "HTTP {status} vom Anbieter"));
        }
        Ok(serde_json::from_str(&resp.body_mut().read_to_string()?)?)
    }

    /// The items the page offers for a select after an event.
    fn items(&self, action: &str, fields: &[(&str, &str)], select: &str) -> Result<Vec<String>> {
        let v = self.event(action, fields)?;
        let values = v["Response"]["values"].as_array().ok_or_else(|| anyhow!(tr!("The provider's answer could not be read", "Antwort des Anbieters unverständlich")))?;
        let field = values.iter().find(|f| f["name"] == select).ok_or_else(|| anyhow!(tr!("The provider's answer lacks {select}", "Antwort des Anbieters ohne {select}")))?;
        Ok(field["items"]
            .as_array()
            .map(|a| a.iter().filter_map(|i| i["item"].as_str()).filter(|s| !s.is_empty()).map(str::to_string).collect())
            .unwrap_or_default())
    }
}

/// The towns the provider serves.
pub fn towns(p: &Provider) -> Result<Vec<String>> {
    Form::open(p)?.items("Placeholder", &[("Ort", ""), ("Strasse", ""), ("Hausnummer", ""), ("Hausnummerzusatz", "")], "Ort")
}

/// The streets of a town.
pub fn streets(p: &Provider, town: &str) -> Result<Vec<String>> {
    Form::open(p)?.items("CITYCHANGED", &[("Ort", town), ("Strasse", ""), ("Hausnummer", ""), ("Hausnummerzusatz", "")], "Strasse")
}

/// The iCal subscription link for one address, from the form's result page.
pub fn feed(p: &Provider, town: &str, street: &str, number: &str) -> Result<String> {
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
    let mut resp = super::agent()
        .post(form.base)
        .header("Content-Type", "application/x-www-form-urlencoded; charset=UTF-8")
        .send(form.body("forward", false, &fields).as_bytes())?;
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
    use super::*;

    #[test]
    fn form_encoding_and_entities() {
        assert_eq!(form_encode("Jahresübersicht 2026"), "Jahres%C3%BCbersicht+2026");
        assert_eq!(form_encode("Bad Schönborn"), "Bad+Sch%C3%B6nborn");
        assert_eq!(entities("Bitte w&auml;hlen Sie &amp; mehr"), "Bitte wählen Sie & mehr");
    }

    #[test]
    fn house_numbers_split() {
        assert_eq!(split_number("11"), ("11".into(), "".into()));
        assert_eq!(split_number("12 a"), ("12".into(), "a".into()));
        assert_eq!(split_number(" 6B "), ("6".into(), "B".into()));
    }
}
