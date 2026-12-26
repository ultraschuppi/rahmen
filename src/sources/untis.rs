//! WebUntis, one login per child: the timetable with cancellations and substitutions
//! (JSON-RPC, the long-standing public interface; where a school has switched that off,
//! the weekly-timetable endpoint of the WebUntis web app) and homework (the web app's
//! endpoint too), both with the session's cookie.

use anyhow::{anyhow, bail, Result};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::settings::UntisKid;

/// An error WebUntis reported by its JSON-RPC code, so callers can tell them apart without
/// reading the (translated) text.
#[derive(Debug)]
struct RpcError {
    code: i64,
    text: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for RpcError {}

/// WebUntis' code for a wrong user name or password.
const BAD_LOGIN: i64 = -8504;

/// The school search did not answer. It runs on Untis' own host, apart from the schools'
/// servers, and can be gone for days while those work (December 2026: taken out of DNS).
/// Callers tell it apart by type and offer the way around it: the school's WebUntis address.
#[derive(Debug)]
pub struct SearchDown(String);

impl std::fmt::Display for SearchDown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SearchDown {}

/// No connection, TLS handshake cut off, timeout: the other side is not there.
fn is_transport(e: &ureq::Error) -> bool {
    matches!(e, ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed)
        || e.to_string().to_lowercase().contains("tls")
}

/// The name of an interface `Session::periods` reports ("JSON-RPC", "app", "web", "REST").
/// A connection error, with a hint when WebUntis itself turned the connection away (no
/// connection, TLS handshake cut off, timeout): that is an outage or a block at Untis, the
/// login is not the problem then.
fn net(e: &ureq::Error) -> String {
    if is_transport(e) {
        tr!(
            "{e}. WebUntis is not reachable from this server right now (outage or block at Untis, see status.untis.com); your login is not the problem. Try again later.",
            "{e}. WebUntis ist von diesem Server aus gerade nicht erreichbar (Störung oder Sperre bei Untis, siehe status.untis.com); an den Zugangsdaten liegt es nicht. Später noch einmal versuchen."
        )
    } else {
        super::guard::explain(e)
    }
}

fn via_name(via: &str) -> String {
    match via {
        "app" => tr!("app interface", "App-Schnittstelle"),
        "web" => tr!("web interface", "Web-Schnittstelle"),
        other => other.to_string(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Period {
    pub date: NaiveDate,
    /// "HH:MM"
    pub start: String,
    pub end: String,
    /// Period number from the school's time grid, if the grid knows the start time.
    pub no: Option<u32>,
    pub subject: String,
    pub subject_long: String,
    pub teacher: String,
    /// The teacher this period normally has, when another one stands in.
    pub orig_teacher: Option<String>,
    pub room: String,
    pub orig_room: Option<String>,
    /// "" | "cancelled" | "irregular"
    pub code: String,
    /// Substitution text, info and lesson text, joined.
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Homework {
    pub date: NaiveDate,
    pub due: NaiveDate,
    pub subject: String,
    pub text: String,
    pub done: bool,
}

/// A hit of the WebUntis school search.
#[derive(Clone, Debug, Serialize)]
pub struct School {
    pub name: String,
    pub address: String,
    pub server: String,
    /// What the "Schule" field needs: the login name, not the display name.
    pub login_name: String,
}

/// The school search's host.
pub const SEARCH_HOSTS: &[&str] = &["mobile.webuntis.com"];

/// The client for a school's WebUntis server: every request carries the password, a session
/// cookie or a token, so it goes to that host alone, over https, and follows a redirect only
/// within it (`Client::within`; the login answers with one).
fn at(host: &str) -> super::registry::Client {
    super::registry::Client::link(&format!("https://{host}/"))
}

use super::registry::{Method, Payload};

fn hdr(k: &'static str, v: &str) -> (&'static str, String) {
    (k, v.to_string())
}

/// The school search behind the WebUntis login page (no account needed).
pub fn search_schools(name: &str) -> Result<Vec<School>> {
    let body = json!({ "id": "rahmen", "method": "searchSchool", "params": [{ "search": name.trim() }], "jsonrpc": "2.0" });
    let down = |e: String| {
        anyhow::Error::new(SearchDown(tr!(
            "The school search at Untis is not reachable right now ({e}); your school's own WebUntis may well work. Open it in a browser and paste its address into “WebUntis server”, e.g. https://example.webuntis.com/WebUntis/?school=example",
            "Die Schulsuche von Untis ist gerade nicht erreichbar ({e}); das WebUntis der Schule selbst kann trotzdem gehen. Im Browser öffnen und die Adresse bei „WebUntis-Server“ einfügen, z. B. https://example.webuntis.com/WebUntis/?school=example"
        )))
    };
    let resp = super::registry::Client::fixed(SEARCH_HOSTS)
        .post("https://mobile.webuntis.com/ms/schoolquery2")?
        .header("Content-Type", "application/json")
        .send_json(&body)
        // the guard refusing it counts as gone too: in December 2026 the search's name pointed
        // at 127.0.0.1, and a school with its own server must still be found then
        .map_err(|e| match &e {
            ureq::Error::Other(_) => down(tr!("its address leads nowhere", "seine Adresse führt ins Leere")),
            e if is_transport(e) => down(e.to_string()),
            e => anyhow!(tr!("School search unreachable: {e}", "Schulsuche nicht erreichbar: {e}")),
        })?;
    // a search that answers with a server error is as gone as one that does not answer
    if resp.status().is_server_error() {
        return Err(down(format!("HTTP {}", resp.status().as_u16())));
    }
    let v: Value = resp.into_body().read_json().map_err(|e| anyhow!(tr!("School search: answer could not be read: {e}", "Schulsuche: Antwort unverständlich: {e}")))?;
    if let Some(err) = v.get("error") {
        let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
        if code == -6003 {
            bail!(tr!("too many matches, please be more specific", "zu viele Treffer, bitte genauer eingeben"));
        }
        let m = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
        bail!(tr!("School search: {m} ({code})", "Schulsuche: {m} ({code})"));
    }
    let hits = v.pointer("/result/schools").and_then(|s| s.as_array()).cloned().unwrap_or_default();
    let str_of = |h: &Value, k: &str| h.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    Ok(hits
        .iter()
        .map(|h| School { name: str_of(h, "displayName"), address: str_of(h, "address"), server: str_of(h, "server"), login_name: str_of(h, "loginName") })
        .filter(|s| !s.login_name.is_empty())
        .collect())
}

/// What the form sent in the shape it is stored in: a pasted WebUntis address becomes server
/// and login name, the rest is trimmed. Run it before comparing with the stored login (the
/// stored password only goes back to the same server), or a pasted address would lose it.
pub fn tidy(k: &mut UntisKid) {
    k.school = k.school.trim().to_string();
    if let Some(school) = school_in_address(&k.server) {
        k.school = school;
    }
    k.server = host(&k.server);
    k.user = k.user.trim().to_string();
}

/// A school with a server of its own, `<login name>.webuntis.com`: found by a made-up login
/// the school turns away. None when there is no such server (or it does not answer).
fn dedicated(school: &str) -> Option<String> {
    // the name becomes part of a host: nothing that could point the probe elsewhere
    if school.is_empty() || !school.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return None;
    }
    let server = format!("{}.webuntis.com", school.to_lowercase());
    let r = rpc(&server, school, "", "authenticate", json!({ "user": "probe", "password": "probe", "client": "rahmen" }));
    matches!(r, Err(e) if e.downcast_ref::<RpcError>().is_some_and(|r| r.code == BAD_LOGIN)).then_some(server)
}

/// Fills in what was left out or typed as the school's display name: the server from the
/// school, the login name from a dedicated server, both from the school search. A pasted
/// WebUntis address gives both without the search.
pub fn resolve(kid: &UntisKid) -> Result<UntisKid> {
    let mut k = kid.clone();
    tidy(&mut k);
    if k.server.is_empty() && k.school.is_empty() {
        bail!(tr!("School missing: enter the school's name or login name", "Schule fehlt: Name oder Anmeldename der Schule eintragen"));
    }
    if k.school.is_empty() {
        // a dedicated server such as example-gym.webuntis.com carries the login name
        k.school = k.server.split('.').next().unwrap_or("").to_string();
        return Ok(k);
    }
    let display_like = k.school.contains(char::is_whitespace) || k.school.contains('.');
    if !k.server.is_empty() && !display_like {
        return Ok(k);
    }
    let hits = match search_schools(&k.school) {
        Ok(hits) => hits,
        // without the search a login name still finds a school that has its own server
        Err(e) if e.downcast_ref::<SearchDown>().is_some() && !display_like => match dedicated(&k.school) {
            Some(server) => {
                k.server = server;
                return Ok(k);
            }
            None => return Err(e),
        },
        Err(e) => return Err(e),
    };
    let school = k.school.clone();
    let hit = match hits.len() {
        0 if !display_like => {
            // a login name the search does not know: perhaps on a dedicated server
            match dedicated(&k.school) {
                Some(server) => {
                    k.server = server;
                    return Ok(k);
                }
                None => bail!(tr!(
                    "School “{school}” not found: enter the school's name, e.g. “Springfield High School”",
                    "Schule „{school}“ nicht gefunden: Namen der Schule eintragen, z. B. „Gymnasium Musterstadt“"
                )),
            }
        }
        0 => bail!(tr!("School “{school}” not found: try another spelling or add the town", "Schule „{school}“ nicht gefunden: anders schreiben oder den Ort dazu")),
        1 => &hits[0],
        _ => hits.iter().find(|h| h.login_name.eq_ignore_ascii_case(&k.school) || (!k.server.is_empty() && h.server == k.server)).ok_or_else(|| {
            let list = hits.iter().map(|h| format!("{} ({})", h.name, h.address)).collect::<Vec<_>>().join("; ");
            anyhow!(tr!("School “{school}” is ambiguous: {list}", "Schule „{school}“ ist mehrdeutig: {list}"))
        })?,
    };
    k.server = hit.server.clone();
    k.school = hit.login_name.clone();
    Ok(k)
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct KidData {
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// (type, id) whose timetable this is
    pub element: (i64, i64),
    pub periods: Vec<Period>,
    pub homework: Vec<Homework>,
    /// Homework is a second, less official interface: when it fails the timetable still counts.
    pub homework_error: Option<String>,
}

impl Default for Period {
    fn default() -> Self {
        Period {
            date: NaiveDate::from_ymd_opt(2000, 1, 1).unwrap(),
            start: String::new(),
            end: String::new(),
            no: None,
            subject: String::new(),
            subject_long: String::new(),
            teacher: String::new(),
            orig_teacher: None,
            room: String::new(),
            orig_room: None,
            code: String::new(),
            text: String::new(),
        }
    }
}

fn base64(s: &str) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for chunk in b.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (chunk.get(1).copied().unwrap_or(0) as u32) << 8 | chunk.get(2).copied().unwrap_or(0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn host(server: &str) -> String {
    server.trim().trim_start_matches("https://").trim_start_matches("http://").split(['/', '?', '#']).next().unwrap_or("").to_string()
}

/// The school's login name from a WebUntis address as the browser shows it
/// (`https://example.webuntis.com/WebUntis/?school=example#/basic/login`), if it carries one.
fn school_in_address(address: &str) -> Option<String> {
    let raw = address.split(['?', '&', '#']).find_map(|part| part.strip_prefix("school="))?;
    let (mut out, mut bytes) = (Vec::new(), raw.bytes());
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
            }
            _ => out.push(b),
        }
    }
    let school = String::from_utf8(out).ok()?.trim().to_string();
    (!school.is_empty()).then_some(school)
}

pub struct Session {
    host: String,
    school: String,
    /// JSON-RPC session (authenticate).
    cookie: String,
    /// The web app's own session (j_spring_security_check), for its endpoints; None if that login failed.
    web_cookie: Option<String>,
    /// Bearer token of the web session, for the REST API.
    token: Option<String>,
    tenant: Option<String>,
    /// What went wrong on the web side, for the settings page.
    pub web_note: Option<String>,
    /// The Untis Mobile session, once something needed it (Err: why it could not be made).
    mobile: std::cell::OnceCell<std::result::Result<Mobile, String>>,
    pub person_type: i64,
    pub person_id: i64,
    pub klasse_id: i64,
}

/// Cookies from a response's Set-Cookie headers as one Cookie header value.
fn cookie_header(resp: &ureq::http::Response<ureq::Body>) -> String {
    resp.headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The web app's login: cookies that its endpoints accept.
fn web_login(host: &str, school: &str, user: &str, password: &str) -> Result<String> {
    let url = format!("https://{host}/WebUntis/j_spring_security_check");
    let resp = at(host)
        .within(Method::Post, &url, &[hdr("Accept", "application/json")], Payload::Form(&[("school", school), ("j_username", user), ("j_password", password), ("token", "")]))
        .map_err(|e| { let e = net(&e); anyhow!(tr!("Web login: {e}", "Web-Login: {e}")) })?;
    let status = resp.status().as_u16();
    let cookie = cookie_header(&resp);
    let body = resp.into_body().read_to_string().unwrap_or_default();
    let state = serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("state").and_then(|s| s.as_str()).map(|s| s.to_string())).unwrap_or_default();
    if status >= 400 {
        bail!(tr!("Web login: HTTP {status}", "Web-Login: HTTP {status}"));
    }
    if state != "SUCCESS" {
        let state = if state.is_empty() { tr!("unexpected answer", "unerwartete Antwort") } else { state };
        bail!(tr!("Web login: {state}", "Web-Login: {state}"));
    }
    if !cookie.contains("JSESSIONID") {
        bail!(tr!("Web login: no session received", "Web-Login: keine Sitzung erhalten"));
    }
    Ok(cookie)
}

/// The payload of a JWT, if it parses.
fn jwt_payload(token: &str) -> Option<Value> {
    let part = token.split('.').nth(1)?;
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = vec![];
    for c in part.bytes() {
        let v = T.iter().position(|&t| t == c)? as u32;
        bits = (bits << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    serde_json::from_slice(&out).ok()
}

fn rpc_url(host: &str, school: &str) -> String {
    let school_q: String = school.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("https://{host}/WebUntis/jsonrpc.do?school={school_q}")
}

fn rpc(host: &str, school: &str, cookie: &str, method: &str, params: Value) -> Result<Value> {
    let body = json!({ "id": "rahmen", "method": method, "params": params, "jsonrpc": "2.0" });
    let url = rpc_url(host, school);
    let mut headers = vec![hdr("Content-Type", "application/json")];
    if !cookie.is_empty() {
        headers.push(hdr("Cookie", cookie));
    }
    let resp = at(host).within(Method::Post, &url, &headers, Payload::Json(&body)).map_err(|e| { let e = net(&e); anyhow!(tr!("{host} unreachable: {e}", "{host} nicht erreichbar: {e}")) })?;
    let v: Value = resp.into_body().read_json().map_err(|e| anyhow!(tr!("Could not read the answer from {host}: {e}", "Antwort von {host} unverständlich: {e}")))?;
    if let Some(err) = v.get("error") {
        let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
        let text = match code {
            BAD_LOGIN => tr!("user name or password wrong", "Benutzername oder Passwort falsch"),
            -8500 => tr!("school unknown (check the school name)", "Schule unbekannt (Schulname prüfen)"),
            -8509 => tr!("no right to this timetable", "kein Recht auf diesen Stundenplan"),
            -8520 => tr!("not logged in", "nicht angemeldet"),
            _ => format!("WebUntis: {msg} ({code})"),
        };
        return Err(RpcError { code, text }.into());
    }
    v.get("result").cloned().ok_or_else(|| anyhow!(tr!("WebUntis: empty answer to {method}", "WebUntis: leere Antwort auf {method}")))
}

pub fn login(kid: &UntisKid) -> Result<Session> {
    let host = host(&kid.server);
    if host.is_empty() || kid.school.trim().is_empty() || kid.user.trim().is_empty() {
        bail!(tr!("Server, school and user name are missing", "Server, Schule und Benutzername fehlen"));
    }
    let school = kid.school.trim().to_string();
    let r = rpc(&host, &school, "", "authenticate", json!({ "user": kid.user.trim(), "password": kid.password, "client": "rahmen" }))?;
    let sid = r.get("sessionId").and_then(|s| s.as_str()).ok_or_else(|| anyhow!(tr!("WebUntis: no session", "WebUntis: keine Sitzung")))?;
    let mut s = Session {
        cookie: format!("JSESSIONID={sid}; schoolname=\"_{}\"", base64(&school)),
        host,
        school,
        web_cookie: None,
        token: None,
        tenant: None,
        web_note: None,
        mobile: std::cell::OnceCell::new(),
        person_type: r.get("personType").and_then(|v| v.as_i64()).unwrap_or(0),
        person_id: r.get("personId").and_then(|v| v.as_i64()).unwrap_or(0),
        klasse_id: r.get("klasseId").and_then(|v| v.as_i64()).unwrap_or(0),
    };
    // the web app's session as well: its endpoints do not take the JSON-RPC one
    match web_login(&s.host, &s.school, kid.user.trim(), &kid.password) {
        Ok(c) => {
            s.web_cookie = Some(c);
            match s.web_get_text("api/token/new") {
                Ok(t) if t.split('.').count() == 3 => {
                    s.tenant = jwt_payload(&t).and_then(|p| p.get("tenant_id").map(|v| v.to_string().trim_matches('"').to_string()));
                    s.token = Some(t.trim().to_string());
                }
                Ok(_) => s.web_note = Some(tr!("no token", "kein Token")),
                Err(e) => s.web_note = Some(format!("Token: {e}")),
            }
        }
        Err(e) => s.web_note = Some(e.to_string()),
    }
    Ok(s)
}

fn ymd(v: Option<&Value>) -> Option<NaiveDate> {
    let n = v?.as_i64()?;
    NaiveDate::from_ymd_opt((n / 10000) as i32, ((n / 100) % 100) as u32, (n % 100) as u32)
}
fn hhmm(v: Option<&Value>) -> String {
    let n = v.and_then(|v| v.as_i64()).unwrap_or(0);
    format!("{:02}:{:02}", n / 100, n % 100)
}
fn to_int(d: NaiveDate) -> i64 {
    d.year() as i64 * 10000 + d.month() as i64 * 100 + d.day() as i64
}

/// start time (hhmm) → period number, per weekday (1 = Sunday … 7 = Saturday, as WebUntis counts).
pub type Grid = HashMap<u32, Vec<(i64, u32)>>;

impl Session {
    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        rpc(&self.host, &self.school, &self.cookie, method, params)
    }

    pub fn timegrid(&self) -> Result<Grid> {
        let r = self.call("getTimegridUnits", json!({}))?;
        let mut g = Grid::new();
        for day in r.as_array().cloned().unwrap_or_default() {
            let d = day.get("day").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            let units = day.get("timeUnits").and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let v: Vec<(i64, u32)> = units
                .iter()
                .filter_map(|u| Some((u.get("startTime")?.as_i64()?, u.get("name")?.as_str()?.trim().parse::<u32>().ok()?)))
                .collect();
            g.insert(d, v);
        }
        Ok(g)
    }

    pub fn timetable(&self, elem_type: i64, elem_id: i64, from: NaiveDate, to: NaiveDate) -> Result<Vec<Value>> {
        let r = self.call(
            "getTimetable",
            json!({ "options": {
                "element": { "id": elem_id, "type": elem_type },
                "startDate": to_int(from), "endDate": to_int(to),
                "showInfo": true, "showSubstText": true, "showLsText": true, "showLsNumber": true, "showStudentgroup": false,
                "klasseFields": ["id", "name"], "roomFields": ["id", "name"], "subjectFields": ["id", "name", "longname"], "teacherFields": ["id", "name"]
            }}),
        )?;
        Ok(r.as_array().cloned().unwrap_or_default())
    }

    /// GET on the web app's own API with its session (falls back to the JSON-RPC one); body as text.
    fn web_get_text(&self, path_and_query: &str) -> Result<String> {
        let url = format!("https://{}/WebUntis/{path_and_query}", self.host);
        let mut headers = vec![
            hdr("Cookie", self.web_cookie.as_deref().unwrap_or(&self.cookie)),
            hdr("Accept", "application/json, text/plain, */*"),
            hdr("X-Requested-With", "XMLHttpRequest"),
        ];
        if let Some(t) = &self.token {
            headers.push(("Authorization", format!("Bearer {t}")));
        }
        if let Some(t) = &self.tenant {
            headers.push(hdr("Tenant-Id", t));
        }
        let resp = at(&self.host).within(Method::Get, &url, &headers, Payload::Empty).map_err(|e| anyhow!("{}", net(&e)))?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            // WebUntis says why in a small JSON body
            let body = resp.into_body().read_to_string().unwrap_or_default();
            let why = serde_json::from_str::<Value>(&body).ok().and_then(|v| v.get("errorMessage").and_then(|m| m.as_str()).map(|m| format!(": {m}"))).unwrap_or_default();
            bail!(match status {
                401 | 403 => tr!("no access (HTTP {status}{why})", "kein Zugriff (HTTP {status}{why})"),
                404 => tr!("interface not available (HTTP 404)", "Schnittstelle nicht vorhanden (HTTP 404)"),
                s => format!("HTTP {s}{why}"),
            });
        }
        resp.into_body().read_to_string().map_err(|e| anyhow!(tr!("unreadable: {e}", "unlesbar: {e}")))
    }

    fn web_get(&self, path_and_query: &str) -> Result<Value> {
        let t = self.web_get_text(path_and_query)?;
        serde_json::from_str(&t).map_err(|e| anyhow!(tr!("could not be read: {e}", "unverständlich: {e}")))
    }

    /// The REST API's weekly timetable (what the current WebUntis web app shows).
    /// `elem_type` 5 = student, 1 = class, 2 = teacher.
    pub fn timetable_rest(&self, elem_type: i64, elem_id: i64, from: NaiveDate, to: NaiveDate) -> Result<Vec<Period>> {
        if self.token.is_none() {
            bail!(tr!("no token", "kein Token"));
        }
        let (rt, tt) = match elem_type {
            5 => ("STUDENT", "MY_TIMETABLE"),
            2 => ("TEACHER", "MY_TIMETABLE"),
            _ => ("CLASS", "STANDARD"),
        };
        let v = self.web_get(&format!(
            "api/rest/view/v1/timetable/entries?start={}&end={}&format=2&resourceType={rt}&resources={elem_id}&periodTypes=&timetableType={tt}",
            from.format("%Y-%m-%d"),
            to.format("%Y-%m-%d")
        ))?;
        if v.get("days").is_none() {
            bail!(tr!("REST: no days in the answer", "REST: keine Tage in der Antwort"));
        }
        Ok(map_periods_rest(&v))
    }

    /// The homework interface of the WebUntis web app.
    pub fn homework(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<Homework>> {
        let v = self.web_get(&format!("api/homeworks/lessons?startDate={}&endDate={}", to_int(from), to_int(to)))?;
        Ok(map_homework(&v))
    }

    /// The weekly timetable as the WebUntis web app loads it: the week that holds `day`.
    /// Works where a school has switched JSON-RPC timetables off for pupils.
    pub fn timetable_week_web(&self, elem_type: i64, elem_id: i64, day: NaiveDate) -> Result<Vec<Period>> {
        let v = self.web_get(&format!(
            "api/public/timetable/weekly/data?elementType={elem_type}&elementId={elem_id}&date={}&formatId=1",
            day.format("%Y-%m-%d")
        ))?;
        if let Some(e) = v.pointer("/data/error").or_else(|| v.pointer("/data/result/error")) {
            let msg = e.pointer("/data/messageKey").or_else(|| e.get("message")).and_then(|m| m.as_str()).map(str::to_string).unwrap_or_else(|| tr!("error", "Fehler"));
            bail!("WebUntis: {msg}");
        }
        if v.pointer("/data/result/data").is_none() {
            bail!(tr!("WebUntis: no timetable data in the answer", "WebUntis: keine Stundenplandaten in der Antwort"));
        }
        Ok(map_periods_web(&v, elem_id))
    }

    /// Periods between two dates: JSON-RPC first, then the Untis Mobile app's interface, then the
    /// web app's weekly data, then its REST API. Returns the periods, homework the app's interface
    /// delivered along (empty otherwise) and the name of the interface that answered.
    pub fn periods(&self, kid: &UntisKid, elem_type: i64, elem_id: i64, from: NaiveDate, to: NaiveDate, grid: &Grid) -> Result<(Vec<Period>, Vec<Homework>, &'static str)> {
        let first = match self.periods_range(kid, elem_type, elem_id, from, to, grid, true) {
            Ok(r) => return Ok(r),
            Err(e) => e,
        };
        // Some schools let pupils see only today and the next school day: a wider request is
        // refused outright. Then ask day by day and keep what is allowed.
        let (mut periods, mut homework, mut via) = (vec![], vec![], "");
        let mut last = first.to_string();
        let mut day = from;
        while day <= to {
            match self.periods_range(kid, elem_type, elem_id, day, day, grid, false) {
                Ok((p, h, v)) => {
                    periods.extend(p);
                    homework.extend(h);
                    via = v;
                }
                Err(e) => last = e.to_string(),
            }
            day += chrono::Duration::days(1);
        }
        if via.is_empty() {
            bail!("{last}");
        }
        let (name, way, n) = (&kid.name, via_name(via), periods.len());
        tracing::info!("{}", trh!("Untis {name}: only day by day ({way}), {n} periods", "Untis {name}: nur tageweise abrufbar ({way}), {n} Stunden"));
        Ok((periods, homework, via))
    }

    /// The Untis Mobile session, made on first use (one password login per session).
    fn mobile(&self, kid: &UntisKid) -> Result<&Mobile> {
        self.mobile.get_or_init(|| Mobile::login(kid).map_err(|e| e.to_string())).as_ref().map_err(|e| anyhow!("{e}"))
    }

    /// One range through the interfaces in turn; `all_ways` adds the two weekly web interfaces.
    fn periods_range(&self, kid: &UntisKid, elem_type: i64, elem_id: i64, from: NaiveDate, to: NaiveDate, grid: &Grid, all_ways: bool) -> Result<(Vec<Period>, Vec<Homework>, &'static str)> {
        let mut errors = vec![];
        match self.timetable(elem_type, elem_id, from, to) {
            Ok(raw) => return Ok((map_periods(&raw, grid), vec![], "JSON-RPC")),
            Err(e) => errors.push(e.to_string()),
        };
        // the app's way; its own idea of who this is, unless the kid names an element
        let want = (kid.element_type != 0 && kid.element_id != 0).then_some((elem_type, elem_id));
        match self.mobile(kid).and_then(|m| mobile_fetch(m, want, from, to)) {
            Ok((p, h, _)) => return Ok((p, h, "app")),
            Err(e) => errors.push(tr!("App interface: {e}", "App-Schnittstelle: {e}")),
        }
        if !all_ways {
            bail!("{}", errors.join(" · "));
        }
        let finish = |mut all: Vec<Period>, via: &'static str| {
            for p in &mut all {
                let wd = p.date.weekday().num_days_from_sunday() + 1;
                let start_i: i64 = p.start.replace(':', "").parse().unwrap_or(0);
                p.no = grid.get(&wd).and_then(|g| g.iter().find(|(s, _)| *s == start_i).map(|(_, n)| *n));
            }
            all.retain(|p| p.date >= from && p.date <= to);
            all.sort_by(|a, b| (a.date, &a.start, &a.subject).cmp(&(b.date, &b.start, &b.subject)));
            (all, via)
        };
        // the web app's weekly data, week by week from Monday
        let weekly = (|| -> Result<Vec<Period>> {
            let mut day = from - chrono::Duration::days(from.weekday().num_days_from_monday() as i64);
            let mut all = vec![];
            while day <= to {
                all.extend(self.timetable_week_web(elem_type, elem_id, day)?);
                day += chrono::Duration::days(7);
            }
            Ok(all)
        })();
        match weekly {
            Ok(p) => {
                let (p, via) = finish(p, "web");
                return Ok((p, vec![], via));
            }
            Err(e) => errors.push(tr!("Web interface: {e}", "Web-Schnittstelle: {e}")),
        }
        match self.timetable_rest(elem_type, elem_id, from, to) {
            Ok(p) => {
                let (p, via) = finish(p, "REST");
                Ok((p, vec![], via))
            }
            Err(e) => {
                errors.push(format!("REST: {e}"));
                if let Some(n) = &self.web_note {
                    errors.push(n.clone());
                }
                bail!("{}", errors.join(" · "))
            }
        }
    }

    pub fn logout(self) {
        let _ = self.call("logout", json!({}));
    }

    /// Which timetable to ask for: the kid's explicit choice, else the login's own.
    pub fn element_for(&self, kid: &UntisKid) -> Result<(i64, i64)> {
        if kid.element_type != 0 && kid.element_id != 0 {
            return Ok((kid.element_type, kid.element_id));
        }
        match self.person_type {
            5 | 2 if self.person_id != 0 => Ok((self.person_type, self.person_id)),
            _ if self.klasse_id != 0 => Ok((1, self.klasse_id)),
            _ => bail!(tr!(
                "This login has no timetable of its own (a parent's login?). Please enter the child's type and id.",
                "Dieser Zugang hat keinen eigenen Stundenplan (Elternzugang?). Bitte Typ und Id des Kindes eintragen."
            )),
        }
    }
}

pub fn map_homework(v: &Value) -> Vec<Homework> {
    let data = v.get("data").unwrap_or(v);
    let subjects: HashMap<i64, String> = data
        .get("lessons")
        .and_then(|l| l.as_array())
        .map(|a| a.iter().filter_map(|l| Some((l.get("id")?.as_i64()?, l.get("subject")?.as_str()?.to_string()))).collect())
        .unwrap_or_default();
    data.get("homeworks")
        .and_then(|h| h.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|h| {
                    Some(Homework {
                        date: ymd(h.get("date"))?,
                        due: ymd(h.get("dueDate"))?,
                        subject: h.get("lessonId").and_then(|l| l.as_i64()).and_then(|id| subjects.get(&id).cloned()).unwrap_or_default(),
                        text: h.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string(),
                        done: h.get("completed").and_then(|c| c.as_bool()).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn names(p: &Value, field: &str) -> (String, Option<String>) {
    let arr = p.get(field).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let name = arr.iter().filter_map(|x| x.get("name").and_then(|n| n.as_str())).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    let orig = arr.iter().filter_map(|x| x.get("orgname").and_then(|n| n.as_str())).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    (name, (!orig.is_empty()).then_some(orig))
}

/// Raw periods → ours, sorted by date and start.
pub fn map_periods(raw: &[Value], grid: &Grid) -> Vec<Period> {
    let mut out: Vec<Period> = raw
        .iter()
        .filter_map(|p| {
            let date = ymd(p.get("date"))?;
            let start_i = p.get("startTime")?.as_i64()?;
            let wd = date.weekday().num_days_from_sunday() + 1;
            let no = grid.get(&wd).and_then(|g| g.iter().find(|(s, _)| *s == start_i).map(|(_, n)| *n));
            let (su, _) = names(p, "su");
            let su_long = p
                .get("su")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|s| s.get("longname"))
                .and_then(|l| l.as_str())
                .unwrap_or("")
                .to_string();
            let (te, te_orig) = names(p, "te");
            let (ro, ro_orig) = names(p, "ro");
            let text = ["substText", "info", "lstext"]
                .iter()
                .filter_map(|k| p.get(*k).and_then(|v| v.as_str()))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            Some(Period {
                date,
                start: hhmm(p.get("startTime")),
                end: hhmm(p.get("endTime")),
                no,
                subject: if su.is_empty() { su_long.clone() } else { su },
                subject_long: su_long,
                teacher: te,
                orig_teacher: te_orig,
                room: ro,
                orig_room: ro_orig,
                code: p.get("code").and_then(|c| c.as_str()).unwrap_or("").to_string(),
                text,
            })
        })
        .collect();
    out.sort_by(|a, b| (a.date, &a.start, &a.subject).cmp(&(b.date, &b.start, &b.subject)));
    out
}

/// The web app's weekly data → our periods. `elem_id` picks the list in `elementPeriods`.
pub fn map_periods_web(v: &Value, elem_id: i64) -> Vec<Period> {
    let data = match v.pointer("/data/result/data") {
        Some(d) => d,
        None => return vec![],
    };
    // (type, id) → (name, long name)
    let mut names: HashMap<(i64, i64), (String, String)> = HashMap::new();
    for e in data.get("elements").and_then(|e| e.as_array()).cloned().unwrap_or_default() {
        let (Some(t), Some(id)) = (e.get("type").and_then(|x| x.as_i64()), e.get("id").and_then(|x| x.as_i64())) else { continue };
        let name = e.get("name").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        let long = e.get("longName").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
        names.insert((t, id), (name, long));
    }
    let name_of = |t: i64, id: i64| names.get(&(t, id)).map(|(n, _)| n.clone()).unwrap_or_default();
    let periods = data
        .get("elementPeriods")
        .and_then(|p| p.get(elem_id.to_string()).or_else(|| p.as_object().and_then(|o| o.values().next())))
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    periods
        .iter()
        .filter_map(|p| {
            let date = ymd(p.get("date"))?;
            let state = p.get("cellState").and_then(|s| s.as_str()).unwrap_or("STANDARD");
            let mut subject = String::new();
            let mut subject_long = String::new();
            let (mut teacher, mut orig_teacher, mut room, mut orig_room) = (vec![], vec![], vec![], vec![]);
            for e in p.get("elements").and_then(|e| e.as_array()).cloned().unwrap_or_default() {
                let (t, id) = (e.get("type").and_then(|x| x.as_i64()).unwrap_or(0), e.get("id").and_then(|x| x.as_i64()).unwrap_or(0));
                let org = e.get("orgId").and_then(|x| x.as_i64()).unwrap_or(0);
                match t {
                    3 => {
                        if let Some((n, l)) = names.get(&(3, id)) {
                            if subject.is_empty() {
                                subject = n.clone();
                                subject_long = l.clone();
                            }
                        }
                    }
                    2 => {
                        let n = name_of(2, id);
                        if !n.is_empty() {
                            teacher.push(n);
                        }
                        if org != 0 && org != id {
                            let o = name_of(2, org);
                            if !o.is_empty() {
                                orig_teacher.push(o);
                            }
                        }
                    }
                    4 => {
                        let n = name_of(4, id);
                        if !n.is_empty() {
                            room.push(n);
                        }
                        if org != 0 && org != id {
                            let o = name_of(4, org);
                            if !o.is_empty() {
                                orig_room.push(o);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let text = ["substText", "periodText", "lessonText", "periodInfo"]
                .iter()
                .filter_map(|k| p.get(*k).and_then(|v| v.as_str()))
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let code = match state {
                "CANCEL" | "FREE" => "cancelled",
                "STANDARD" | "EXAM" | "" => "",
                _ => "irregular", // SUBSTITUTION, ROOMSUBSTITUTION, ADDITIONAL, SHIFT …
            };
            Some(Period {
                date,
                start: hhmm(p.get("startTime")),
                end: hhmm(p.get("endTime")),
                no: None,
                subject: if subject.is_empty() { subject_long.clone() } else { subject },
                subject_long,
                teacher: teacher.join(", "),
                orig_teacher: (!orig_teacher.is_empty()).then(|| orig_teacher.join(", ")),
                room: room.join(", "),
                orig_room: (!orig_room.is_empty()).then(|| orig_room.join(", ")),
                code: code.to_string(),
                text,
            })
        })
        .collect()
}

/// The REST API's `timetable/entries` → our periods. Resources are told apart by their type,
/// not by their column, so the school's layout does not matter.
pub fn map_periods_rest(v: &Value) -> Vec<Period> {
    let mut out = vec![];
    let str_of = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    for day in v.get("days").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
        for e in day.get("gridEntries").and_then(|g| g.as_array()).cloned().unwrap_or_default() {
            let start = str_of(e.get("duration").unwrap_or(&Value::Null), "start");
            let end = str_of(e.get("duration").unwrap_or(&Value::Null), "end");
            let Ok(date) = NaiveDate::parse_from_str(start.get(..10).unwrap_or(""), "%Y-%m-%d") else { continue };
            let mut p = Period { date, start: start.get(11..16).unwrap_or("").to_string(), end: end.get(11..16).unwrap_or("").to_string(), ..Default::default() };
            let (mut teachers, mut orig_teachers, mut rooms, mut orig_rooms) = (vec![], vec![], vec![], vec![]);
            for k in ["position1", "position2", "position3", "position4", "position5"] {
                for slot in e.get(k).and_then(|p| p.as_array()).cloned().unwrap_or_default() {
                    let cur = slot.get("current").filter(|c| !c.is_null());
                    let rem = slot.get("removed").filter(|c| !c.is_null());
                    let typ = cur.or(rem).map(|c| str_of(c, "type")).unwrap_or_default();
                    let name = |c: Option<&Value>| c.map(|c| if str_of(c, "shortName").is_empty() { str_of(c, "displayName") } else { str_of(c, "shortName") }).unwrap_or_default();
                    match typ.as_str() {
                        "SUBJECT" => {
                            if p.subject.is_empty() {
                                p.subject = name(cur.or(rem));
                                p.subject_long = cur.or(rem).map(|c| str_of(c, "longName")).unwrap_or_default();
                            }
                        }
                        "TEACHER" => {
                            let n = name(cur);
                            if !n.is_empty() {
                                teachers.push(n);
                            }
                            let o = name(rem);
                            if !o.is_empty() {
                                orig_teachers.push(o);
                            }
                        }
                        "ROOM" => {
                            let n = name(cur);
                            if !n.is_empty() {
                                rooms.push(n);
                            }
                            let o = name(rem);
                            if !o.is_empty() {
                                orig_rooms.push(o);
                            }
                        }
                        _ => {}
                    }
                }
            }
            p.teacher = teachers.join(", ");
            p.orig_teacher = (!orig_teachers.is_empty()).then(|| orig_teachers.join(", "));
            p.room = rooms.join(", ");
            p.orig_room = (!orig_rooms.is_empty()).then(|| orig_rooms.join(", "));
            let status = str_of(&e, "status");
            p.code = match status.as_str() {
                "CANCELLED" => "cancelled",
                "REGULAR" | "EXAM" | "" => "",
                _ => "irregular", // CHANGED, SUBSTITUTION, ADDITIONAL, SHIFTED …
            }
            .to_string();
            let texts = e.get("texts").cloned().unwrap_or(Value::Null);
            p.text = ["substitutionText", "lessonText", "lessonInfo", "notesAll"]
                .iter()
                .map(|k| str_of(&e, k))
                .chain(["substitution", "lesson", "info"].iter().map(|k| str_of(&texts, k)))
                .filter(|s| !s.is_empty())
                .fold(Vec::<String>::new(), |mut acc, s| {
                    if !acc.contains(&s) {
                        acc.push(s);
                    }
                    acc
                })
                .join(" · ");
            if p.subject.is_empty() {
                p.subject = str_of(&e, "name");
            }
            out.push(p);
        }
    }
    out
}

// -- the Untis Mobile app's interface ----------------------------------------------------
//
// Every school that lets pupils use the Untis Mobile app serves this one, whatever rights the
// other interfaces have. Login once with the password gives an app secret; each call then
// carries a one-time code computed from it (TOTP), as the app does.

fn sha1(data: &[u8]) -> [u8; 20] {
    sha1_smol::Sha1::from(data).digest().bytes()
}

fn hmac_sha1(key: &[u8], msg: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..20].copy_from_slice(&sha1(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(msg);
    let ih = sha1(&inner);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&ih);
    sha1(&outer)
}

/// Six-digit TOTP (RFC 6238, SHA-1, 30 s) for the given time in milliseconds.
fn totp(secret: &[u8], t_ms: i64) -> u32 {
    let counter = ((t_ms / 1000) / 30) as u64;
    let h = hmac_sha1(secret, &counter.to_be_bytes());
    let o = (h[19] & 0x0f) as usize;
    let code = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]);
    code % 1_000_000
}

fn base32_decode(s: &str) -> Vec<u8> {
    let mut out = vec![];
    let (mut bits, mut n) = (0u32, 0);
    for c in s.trim().bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => continue, // padding, spaces
        } as u32;
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    out
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

pub struct Mobile {
    host: String,
    school: String,
    user: String,
    secret: Vec<u8>,
}

fn rpc_intern(host: &str, school: &str, method: &str, params: Value) -> Result<Value> {
    let url = rpc_url(host, school).replace("jsonrpc.do", "jsonrpc_intern.do");
    let body = json!({ "id": "rahmen", "method": method, "params": [params], "jsonrpc": "2.0" });
    let resp = at(host).within(Method::Post, &url, &[hdr("Content-Type", "application/json")], Payload::Json(&body)).map_err(|e| { let e = net(&e); anyhow!(tr!("{host} unreachable: {e}", "{host} nicht erreichbar: {e}")) })?;
    let v: Value = resp.into_body().read_json().map_err(|e| anyhow!(tr!("Could not read the answer from {host}: {e}", "Antwort von {host} unverständlich: {e}")))?;
    if let Some(err) = v.get("error") {
        let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
        bail!(match code {
            BAD_LOGIN => tr!("user name or password wrong", "Benutzername oder Passwort falsch"),
            -8500 => tr!("school unknown", "Schule unbekannt"),
            -8509 => tr!("no right", "kein Recht"),
            _ => format!("{msg} ({code})"),
        });
    }
    v.get("result").cloned().ok_or_else(|| anyhow!(tr!("empty answer to {method}", "leere Antwort auf {method}")))
}

impl Mobile {
    pub fn login(kid: &UntisKid) -> Result<Mobile> {
        let host = host(&kid.server);
        let school = kid.school.trim().to_string();
        let r = rpc_intern(&host, &school, "getAppSharedSecret", json!({ "userName": kid.user.trim(), "password": kid.password }))?;
        let secret = r.as_str().ok_or_else(|| anyhow!(tr!("no app secret received", "kein App-Geheimnis erhalten")))?;
        Ok(Mobile { host, school, user: kid.user.trim().to_string(), secret: base32_decode(secret) })
    }

    fn auth(&self) -> Value {
        let t = now_ms();
        json!({ "user": self.user, "otp": totp(&self.secret, t), "clientTime": t })
    }

    /// Who this login is: ("STUDENT" | "TEACHER" | "CLASS" | …, id, display name).
    pub fn user_data(&self) -> Result<(String, i64, String)> {
        let r = rpc_intern(&self.host, &self.school, "getUserData2017", json!({ "auth": self.auth() }))?;
        let u = r.get("userData").cloned().unwrap_or(Value::Null);
        Ok((
            u.get("elemType").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            u.get("elemId").and_then(|v| v.as_i64()).unwrap_or(0),
            u.get("displayName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        ))
    }

    /// Timetable with master data (names, time grid) in one answer.
    pub fn timetable(&self, elem_type: &str, elem_id: i64, from: NaiveDate, to: NaiveDate) -> Result<Value> {
        rpc_intern(
            &self.host,
            &self.school,
            "getTimetable2017",
            json!({
                "id": elem_id, "type": elem_type,
                "startDate": from.format("%Y-%m-%d").to_string(), "endDate": to.format("%Y-%m-%d").to_string(),
                "masterDataTimestamp": 0, "timetableTimestamp": 0, "timetableTimestamps": [],
                "auth": self.auth()
            }),
        )
    }
}

fn mobile_type(elem_type: i64) -> &'static str {
    match elem_type {
        5 => "STUDENT",
        2 => "TEACHER",
        4 => "ROOM",
        _ => "CLASS",
    }
}

/// getTimetable2017's answer → periods (with period numbers from its time grid) and homework.
pub fn map_mobile(v: &Value) -> (Vec<Period>, Vec<Homework>) {
    let md = v.get("masterData").cloned().unwrap_or(Value::Null);
    let names = |kind: &str| -> HashMap<i64, (String, String)> {
        md.get(kind)
            .and_then(|a| a.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        let id = e.get("id")?.as_i64()?;
                        let name = e.get("name").and_then(|n| n.as_str()).unwrap_or("").trim().to_string();
                        let long = e.get("longName").and_then(|n| n.as_str()).unwrap_or("").trim().to_string();
                        Some((id, (name, long)))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (subjects, teachers, rooms) = (names("subjects"), names("teachers"), names("rooms"));
    // time grid: weekday (1 = Sunday) → (hhmm, label)
    let mut grid = Grid::new();
    for d in md.pointer("/timeGrid/days").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let wd = match d.get("day").and_then(|x| x.as_str()).unwrap_or("") {
            "SUN" => 1,
            "MON" => 2,
            "TUE" => 3,
            "WED" => 4,
            "THU" => 5,
            "FRI" => 6,
            "SAT" => 7,
            _ => continue,
        };
        let units = d
            .get("units")
            .and_then(|u| u.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|u| {
                        let st = u.get("startTime")?.as_str()?.trim_start_matches('T').replace(':', "").parse::<i64>().ok()?;
                        let label = u.get("label")?.as_str()?.trim().parse::<u32>().ok()?;
                        Some((st, label))
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        grid.insert(wd, units);
    }
    let mut periods = vec![];
    let mut homework = vec![];
    for p in v.pointer("/timetable/periods").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let start = p.get("startDateTime").and_then(|s| s.as_str()).unwrap_or("");
        let end = p.get("endDateTime").and_then(|s| s.as_str()).unwrap_or("");
        let Ok(date) = NaiveDate::parse_from_str(start.get(..10).unwrap_or(""), "%Y-%m-%d") else { continue };
        let mut per = Period { date, start: start.get(11..16).unwrap_or("").to_string(), end: end.get(11..16).unwrap_or("").to_string(), ..Default::default() };
        let (mut te, mut te_o, mut ro, mut ro_o) = (vec![], vec![], vec![], vec![]);
        for e in p.get("elements").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
            let id = e.get("id").and_then(|x| x.as_i64()).unwrap_or(0);
            let org = e.get("orgId").and_then(|x| x.as_i64()).unwrap_or(0);
            match e.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "SUBJECT" => {
                    if let Some((n, l)) = subjects.get(&id) {
                        if per.subject.is_empty() {
                            per.subject = n.clone();
                            per.subject_long = l.clone();
                        }
                    }
                }
                "TEACHER" => {
                    if let Some((n, _)) = teachers.get(&id) {
                        if !n.is_empty() {
                            te.push(n.clone());
                        }
                    }
                    if org != 0 && org != id {
                        if let Some((n, _)) = teachers.get(&org) {
                            te_o.push(n.clone());
                        }
                    }
                }
                "ROOM" => {
                    if let Some((n, _)) = rooms.get(&id) {
                        if !n.is_empty() {
                            ro.push(n.clone());
                        }
                    }
                    if org != 0 && org != id {
                        if let Some((n, _)) = rooms.get(&org) {
                            ro_o.push(n.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        per.teacher = te.join(", ");
        per.orig_teacher = (!te_o.is_empty()).then(|| te_o.join(", "));
        per.room = ro.join(", ");
        per.orig_room = (!ro_o.is_empty()).then(|| ro_o.join(", "));
        let states: Vec<String> = p.get("is").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        per.code = if states.iter().any(|s| s == "CANCELLED") {
            "cancelled"
        } else if states.iter().all(|s| s == "REGULAR" || s == "EXAM") && per.orig_teacher.is_none() && per.orig_room.is_none() {
            ""
        } else {
            "irregular"
        }
        .to_string();
        let texts = p.get("text").cloned().unwrap_or(Value::Null);
        per.text = ["substitution", "lesson", "info"]
            .iter()
            .filter_map(|k| texts.get(*k).and_then(|t| t.as_str()))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let wd = date.weekday().num_days_from_sunday() + 1;
        let start_i: i64 = per.start.replace(':', "").parse().unwrap_or(0);
        per.no = grid.get(&wd).and_then(|g| g.iter().find(|(s, _)| *s == start_i).map(|(_, n)| *n));
        for h in p.get("homeWorks").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
            let d = |k: &str| h.get(k).and_then(|s| s.as_str()).and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            if let (Some(hd), Some(due)) = (d("startDate"), d("endDate")) {
                let hw = Homework {
                    date: hd,
                    due,
                    subject: per.subject.clone(),
                    text: h.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string(),
                    done: h.get("completed").and_then(|c| c.as_bool()).unwrap_or(false),
                };
                if !hw.text.is_empty() && !homework.contains(&hw) {
                    homework.push(hw);
                }
            }
        }
        periods.push(per);
    }
    periods.sort_by(|a, b| (a.date, &a.start, &a.subject).cmp(&(b.date, &b.start, &b.subject)));
    (periods, homework)
}

/// The app's way: find out who this is, fetch. `want` is the kid's explicit element, if any.
pub fn mobile_fetch(m: &Mobile, want: Option<(i64, i64)>, from: NaiveDate, to: NaiveDate) -> Result<(Vec<Period>, Vec<Homework>, (String, i64))> {
    let (t, id) = match want {
        Some((t, id)) => (mobile_type(t).to_string(), id),
        None => {
            let (t, id, _) = m.user_data()?;
            if id == 0 {
                bail!(tr!("App interface: login without a timetable of its own", "App-Schnittstelle: Zugang ohne eigenen Stundenplan"));
            }
            (t, id)
        }
    };
    let v = m.timetable(&t, id, from, to)?;
    let (p, h) = map_mobile(&v);
    Ok((p, h, (t, id)))
}

/// The plan for the login's own element, else (pupils) the class's plan.
/// Returns periods, homework that came along, the element used and the interface that answered.
fn plan(s: &Session, kid: &UntisKid, from: NaiveDate, to: NaiveDate, grid: &Grid) -> Result<(Vec<Period>, Vec<Homework>, (i64, i64), &'static str)> {
    let (t, id) = s.element_for(kid)?;
    match s.periods(kid, t, id, from, to, grid) {
        Ok((p, h, via)) => Ok((p, h, (t, id), via)),
        // a student login without the right to its own plan: the class's plan
        Err(e) if t == 5 && kid.element_type == 0 && s.klasse_id != 0 => {
            let name = &kid.name;
            tracing::info!("{}", trh!("Untis {name}: {e}; taking the class timetable", "Untis {name}: {e}; nehme den Klassenplan"));
            let (p, h, via) = s.periods(kid, 1, s.klasse_id, from, to, grid).map_err(|e2| anyhow!(tr!("{e} · class timetable: {e2}", "{e} · Klassenplan: {e2}")))?;
            Ok((p, h, (1, s.klasse_id), via))
        }
        Err(e) => Err(e),
    }
}

/// Everything for one child between two dates.
pub fn fetch(kid: &UntisKid, from: NaiveDate, to: NaiveDate) -> Result<KidData> {
    let kid = &resolve(kid)?;
    let s = login(kid)?;
    let result = (|| -> Result<KidData> {
        let grid = s.timegrid().unwrap_or_default();
        let (periods, app_homework, element, via) = plan(&s, kid, from, to, &grid)?;
        let (name, n, way) = (&kid.name, periods.len(), via_name(via));
        tracing::debug!("{}", trh!("Untis {name}: {n} periods via {way}", "Untis {name}: {n} Stunden über {way}"));
        let (homework, homework_error) = match s.homework(from, to) {
            Ok(h) => (h, None),
            Err(_) if !app_homework.is_empty() => (app_homework, None),
            Err(e) => (vec![], Some(e.to_string())),
        };
        Ok(KidData { from, to, element, periods, homework, homework_error })
    })();
    s.logout();
    result
}

/// For the settings page: logs in, fetches today, says what it found.
pub fn test(kid: &UntisKid, today: NaiveDate) -> Result<String> {
    let given = kid;
    let kid = &resolve(kid)?;
    let found = if kid.server != host(&given.server) || kid.school != given.school.trim() {
        let (school, server) = (&kid.school, &kid.server);
        tr!("School {school} on {server} · ", "Schule {school} auf {server} · ")
    } else {
        String::new()
    };
    let s = login(kid)?;
    let who = match s.person_type {
        5 => tr!("pupil", "Schüler"),
        2 => tr!("teacher", "Lehrkraft"),
        12 => tr!("parent", "Eltern"),
        _ => tr!("login", "Zugang"),
    };
    let result = (|| -> Result<String> {
        let grid = s.timegrid().unwrap_or_default();
        let week_end = today + chrono::Duration::days(6);
        let (periods, app_hw, (t, id), via) = plan(&s, kid, today, week_end, &grid)?;
        let today_n = periods.iter().filter(|p| p.date == today).count();
        let hw = match s.homework(today, week_end) {
            Ok(h) => {
                let n = h.len();
                tr!("{n} homework entries", "{n} Hausaufgaben")
            }
            Err(_) if !app_hw.is_empty() => {
                let n = app_hw.len();
                tr!("{n} homework entries (app)", "{n} Hausaufgaben (App)")
            }
            Err(e) => tr!("homework not available ({e})", "Hausaufgaben nicht abrufbar ({e})"),
        };
        let web = match (&s.web_cookie, &s.token, &s.web_note) {
            (Some(_), Some(_), _) => String::new(),
            (_, _, Some(n)) => tr!(" · web session: {n}", " · Web-Sitzung: {n}"),
            _ => String::new(),
        };
        let (person, way, n) = (s.person_id, via_name(via), periods.len());
        let kind = match t {
            1 => tr!("class", "Klasse"),
            5 => tr!("pupil", "Schüler"),
            2 => tr!("teacher", "Lehrkraft"),
            _ => tr!("element", "Element"),
        };
        let until = match crate::i18n::lang() {
            crate::i18n::Lang::De => week_end.format("%d.%m.").to_string(),
            crate::i18n::Lang::En => week_end.format("%d/%m").to_string(),
        };
        Ok(tr!(
            "{found}Logged in as {who} (id {person}), timetable of {kind} {id} via {way}: today {today_n} periods, until {until} {n} · {hw}{web}",
            "{found}Angemeldet als {who} (Id {person}), Stundenplan von {kind} {id} über {way}: heute {today_n} Stunden, bis {until} {n} · {hw}{web}"
        ))
    })();
    s.logout();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A school's client reaches its server and nothing else: not another host (where a
    /// password or cookie would go), not one with a user part, not the search.
    #[test]
    fn a_school_client_reaches_its_server_alone() {
        let c = at("neilo.webuntis.com");
        assert!(c.post("https://neilo.webuntis.com/WebUntis/jsonrpc.do?school=gym").is_ok());
        assert!(c.get("https://Neilo.WebUntis.com/WebUntis/api/token/new").is_ok());
        for other in ["https://attacker.example/WebUntis/jsonrpc.do", "https://neilo.webuntis.com.attacker.example/", "https://user@neilo.webuntis.com/", "https://mobile.webuntis.com/ms/schoolquery2"] {
            assert!(c.post(other).is_err(), "{other}");
            assert!(c.within(Method::Post, other, &[], Payload::Empty).is_err(), "{other}");
        }
        // a server field with a user part reaches nothing
        assert!(at("kid@neilo.webuntis.com").post("https://kid@neilo.webuntis.com/").is_err());
        let search = super::super::registry::Client::fixed(SEARCH_HOSTS);
        assert!(search.post("https://mobile.webuntis.com/ms/schoolquery2").is_ok());
        assert!(search.post("https://neilo.webuntis.com/WebUntis/jsonrpc.do").is_err());
    }

    /// The school search through its client: `cargo test --release live_school_search -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_school_search() {
        match search_schools("Gymnasium Karlsruhe") {
            Ok(hits) => println!("schools: {}, e.g. on {}", hits.len(), hits.first().map(|h| h.server.as_str()).unwrap_or("-")),
            // a search that is gone must say so, so `resolve` falls back to a school's own server
            Err(e) => {
                println!("search down: {e}");
                assert!(e.downcast_ref::<SearchDown>().is_some(), "{e}");
            }
        }
    }

    #[test]
    fn maps_periods_with_grid_and_substitution() {
        let raw = json!([
            {"id":1,"date":20261221,"startTime":800,"endTime":845,"kl":[{"id":1,"name":"5b"}],"te":[{"id":3,"name":"KOCH","orgname":"MEIER"}],"su":[{"id":9,"name":"M","longname":"Mathematik"}],"ro":[{"id":2,"name":"R12"}],"code":"irregular","substText":"Vertretung"},
            {"id":2,"date":20261221,"startTime":850,"endTime":935,"kl":[{"id":1,"name":"5b"}],"te":[{"id":4,"name":"MEIER"}],"su":[{"id":10,"name":"D","longname":"Deutsch"}],"ro":[{"id":2,"name":"R12"}],"code":"cancelled"},
            {"id":3,"date":20261221,"startTime":955,"endTime":1040,"kl":[{"id":1,"name":"5b"}],"te":[],"su":[{"id":11,"name":"E","longname":"Englisch"}],"ro":[{"id":5,"name":"R20","orgname":"R12"}]}
        ]);
        let mut grid = Grid::new();
        grid.insert(2, vec![(800, 1), (850, 2), (955, 3)]); // Monday
        let p = map_periods(raw.as_array().unwrap(), &grid);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].no, Some(1));
        assert_eq!(p[0].orig_teacher.as_deref(), Some("MEIER"));
        assert_eq!(p[0].text, "Vertretung");
        assert_eq!(p[1].code, "cancelled");
        assert_eq!(p[2].orig_room.as_deref(), Some("R12"));
        assert_eq!(p[2].start, "09:55");
    }

    #[test]
    fn maps_web_app_week() {
        let v = json!({"data":{"result":{"data":{
            "elementIds":[77],
            "elementPeriods":{"77":[
                {"date":20261221,"startTime":800,"endTime":845,"cellState":"SUBSTITUTION","substText":"Vertretung","lessonText":"",
                 "elements":[{"type":1,"id":1,"orgId":0},{"type":2,"id":3,"orgId":4},{"type":3,"id":9,"orgId":0},{"type":4,"id":2,"orgId":0}]},
                {"date":20261221,"startTime":850,"endTime":935,"cellState":"CANCEL",
                 "elements":[{"type":2,"id":4,"orgId":0},{"type":3,"id":10,"orgId":0},{"type":4,"id":2,"orgId":0}]},
                {"date":20261221,"startTime":955,"endTime":1040,"cellState":"ROOMSUBSTITUTION",
                 "elements":[{"type":3,"id":11,"orgId":0},{"type":4,"id":5,"orgId":2}]}
            ]},
            "elements":[
                {"type":1,"id":1,"name":"5b","longName":"5b"},
                {"type":2,"id":3,"name":"KOCH","longName":"Koch"},{"type":2,"id":4,"name":"MEIER","longName":"Meier"},
                {"type":3,"id":9,"name":"M","longName":"Mathematik"},{"type":3,"id":10,"name":"D","longName":"Deutsch"},{"type":3,"id":11,"name":"E","longName":"Englisch"},
                {"type":4,"id":2,"name":"R12","longName":""},{"type":4,"id":5,"name":"R20","longName":""}
            ]}}}});
        let p = map_periods_web(&v, 77);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].subject, "M");
        assert_eq!(p[0].teacher, "KOCH");
        assert_eq!(p[0].orig_teacher.as_deref(), Some("MEIER"));
        assert_eq!(p[0].code, "irregular");
        assert_eq!(p[0].text, "Vertretung");
        assert_eq!(p[1].code, "cancelled");
        assert_eq!(p[2].orig_room.as_deref(), Some("R12"));
        assert_eq!(p[2].start, "09:55");
    }

    #[test]
    fn maps_rest_entries() {
        let v = json!({"days":[{"date":"2026-12-21","gridEntries":[
            {"duration":{"start":"2026-12-21T08:00","end":"2026-12-21T08:45"},"status":"SUBSTITUTION","substitutionText":"Vertretung",
             "position1":[{"current":{"type":"SUBJECT","shortName":"M","longName":"Mathematik"},"removed":null}],
             "position2":[{"current":{"type":"TEACHER","shortName":"KOCH"},"removed":{"type":"TEACHER","shortName":"MEIER"}}],
             "position3":[{"current":{"type":"ROOM","shortName":"R12"},"removed":null}]},
            {"duration":{"start":"2026-12-21T08:50","end":"2026-12-21T09:35"},"status":"CANCELLED",
             "position1":[{"current":{"type":"SUBJECT","shortName":"D","longName":"Deutsch"},"removed":null}],
             "position2":[{"current":{"type":"TEACHER","shortName":"MEIER"},"removed":null}]},
            {"duration":{"start":"2026-12-21T09:55","end":"2026-12-21T10:40"},"status":"REGULAR",
             "position1":[{"current":{"type":"SUBJECT","shortName":"E","longName":"Englisch"},"removed":null}],
             "position3":[{"current":{"type":"ROOM","shortName":"R20"},"removed":{"type":"ROOM","shortName":"R12"}}]}
        ]}]});
        let p = map_periods_rest(&v);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].subject, "M");
        assert_eq!(p[0].orig_teacher.as_deref(), Some("MEIER"));
        assert_eq!(p[0].code, "irregular");
        assert_eq!(p[0].text, "Vertretung");
        assert_eq!(p[1].code, "cancelled");
        assert_eq!(p[2].orig_room.as_deref(), Some("R12"));
        assert_eq!(p[2].start, "09:55");
    }

    #[test]
    fn totp_matches_rfc6238() {
        // RFC 6238, SHA-1, secret "12345678901234567890", T = 59 s → 94287082
        assert_eq!(totp(b"12345678901234567890", 59_000), 287082);
        assert_eq!(hmac_sha1(&[0x0b; 20], b"Hi There")[..4], [0xb6, 0x17, 0x31, 0x86]);
        assert_eq!(base32_decode("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"), b"12345678901234567890");
    }

    #[test]
    fn maps_mobile_timetable() {
        let v = json!({"masterData":{
            "timeGrid":{"days":[{"day":"MON","units":[{"label":"1","startTime":"T08:00","endTime":"T08:45"},{"label":"2","startTime":"T08:50","endTime":"T09:35"}]}]},
            "subjects":[{"id":9,"name":"M","longName":"Mathematik"},{"id":10,"name":"D","longName":"Deutsch"}],
            "teachers":[{"id":3,"name":"KOCH"},{"id":4,"name":"MEIER"}],
            "rooms":[{"id":2,"name":"R12"},{"id":5,"name":"R20"}]},
          "timetable":{"periods":[
            {"startDateTime":"2026-12-21T08:00Z","endDateTime":"2026-12-21T08:45Z","is":["IRREGULAR"],"text":{"substitution":"Vertretung","lesson":"","info":""},
             "elements":[{"type":"SUBJECT","id":9,"orgId":0},{"type":"TEACHER","id":3,"orgId":4},{"type":"ROOM","id":2,"orgId":0}],
             "homeWorks":[{"startDate":"2026-12-21","endDate":"2026-12-23","text":"S. 42 Nr. 3","completed":false}]},
            {"startDateTime":"2026-12-21T08:50Z","endDateTime":"2026-12-21T09:35Z","is":["CANCELLED"],"text":{},
             "elements":[{"type":"SUBJECT","id":10,"orgId":0},{"type":"TEACHER","id":4,"orgId":0},{"type":"ROOM","id":5,"orgId":2}]}
          ]}});
        let (p, h) = map_mobile(&v);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].no, Some(1));
        assert_eq!(p[0].subject, "M");
        assert_eq!(p[0].orig_teacher.as_deref(), Some("MEIER"));
        assert_eq!(p[0].code, "irregular");
        assert_eq!(p[0].text, "Vertretung");
        assert_eq!(p[1].code, "cancelled");
        assert_eq!(p[1].orig_room.as_deref(), Some("R12"));
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].subject, "M");
        assert_eq!(h[0].due, NaiveDate::from_ymd_opt(2026, 12, 23).unwrap());
    }

    #[test]
    fn jwt_payload_decodes() {
        // header.payload.sig with payload {"tenant_id":4154800}
        let p = jwt_payload("eyJhbGciOiJIUzI1NiJ9.eyJ0ZW5hbnRfaWQiOjQxNTQ4MDB9.sig").unwrap();
        assert_eq!(p.get("tenant_id").and_then(|v| v.as_i64()), Some(4154800));
    }

    #[test]
    fn maps_homework() {
        let v = json!({"data":{"homeworks":[{"id":1,"lessonId":7,"date":20261221,"dueDate":20261223,"text":"S. 42 Nr. 3","completed":false}],"lessons":[{"id":7,"subject":"M"}]}});
        let h = map_homework(&v);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].subject, "M");
        assert_eq!(h[0].due, NaiveDate::from_ymd_opt(2026, 12, 23).unwrap());
    }

    #[test]
    fn reads_pasted_address() {
        let a = "https://example-gym.webuntis.com/WebUntis/?school=example-gym#/basic/login";
        assert_eq!(host(a), "example-gym.webuntis.com");
        assert_eq!(school_in_address(a).as_deref(), Some("example-gym"));
        // a shared server: the login name is not in the host, and may need decoding
        let b = "nessa.webuntis.com/WebUntis/index.do?foo=1&school=Goethe+Gym%2DX";
        assert_eq!(host(b), "nessa.webuntis.com");
        assert_eq!(school_in_address(b).as_deref(), Some("Goethe Gym-X"));
        assert_eq!(host("example.webuntis.com?school=x"), "example.webuntis.com");
        assert_eq!(school_in_address("example.webuntis.com"), None);
        assert_eq!(school_in_address("x.webuntis.com/?school="), None);
        // the address wins over what stood in the school field, and no search is needed
        let k = resolve(&UntisKid { server: a.into(), school: "Example Gymnasium".into(), ..Default::default() }).unwrap();
        assert_eq!((k.server.as_str(), k.school.as_str()), ("example-gym.webuntis.com", "example-gym"));
    }

    #[test]
    fn probes_only_plain_login_names() {
        // refused before any request: these would make the probe's host something else
        for name in ["localhost:8765/x?", "a/b", "user@host", "a.b", "", "näme"] {
            assert_eq!(dedicated(name), None, "{name}");
        }
    }

    #[test]
    fn base64_matches() {
        assert_eq!(base64("gym-musterstadt"), "Z3ltLW11c3RlcnN0YWR0");
    }
}
