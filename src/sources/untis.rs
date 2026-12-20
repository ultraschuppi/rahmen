//! WebUntis, one login per child: the timetable with cancellations and substitutions
//! (JSON-RPC, the long-standing public interface) and homework (the same endpoint the
//! WebUntis web app uses, with the session's cookie).

use anyhow::{anyhow, bail, Result};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

use crate::settings::UntisKid;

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
    server.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_string()
}

pub struct Session {
    host: String,
    school: String,
    cookie: String,
    pub person_type: i64,
    pub person_id: i64,
    pub klasse_id: i64,
}

fn rpc_url(host: &str, school: &str) -> String {
    let school_q: String = school.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("https://{host}/WebUntis/jsonrpc.do?school={school_q}")
}

fn rpc(host: &str, school: &str, cookie: &str, method: &str, params: Value) -> Result<Value> {
    let body = json!({ "id": "rahmen", "method": method, "params": params, "jsonrpc": "2.0" });
    let mut req = super::agent().post(&rpc_url(host, school)).header("Content-Type", "application/json");
    if !cookie.is_empty() {
        req = req.header("Cookie", cookie);
    }
    let resp = req.send_json(&body).map_err(|e| anyhow!("{host} nicht erreichbar: {e}"))?;
    let v: Value = resp.into_body().read_json().map_err(|e| anyhow!("Antwort von {host} unverständlich: {e}"))?;
    if let Some(err) = v.get("error") {
        let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
        let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("");
        let nice = match code {
            -8504 => "Benutzername oder Passwort falsch".to_string(),
            -8500 => "Schule unbekannt (Schulname prüfen)".to_string(),
            -8509 => "kein Recht auf diesen Stundenplan".to_string(),
            -8520 => "nicht angemeldet".to_string(),
            _ => format!("WebUntis: {msg} ({code})"),
        };
        bail!(nice);
    }
    v.get("result").cloned().ok_or_else(|| anyhow!("WebUntis: leere Antwort auf {method}"))
}

pub fn login(kid: &UntisKid) -> Result<Session> {
    let host = host(&kid.server);
    if host.is_empty() || kid.school.trim().is_empty() || kid.user.trim().is_empty() {
        bail!("Server, Schule und Benutzername fehlen");
    }
    let r = rpc(&host, kid.school.trim(), "", "authenticate", json!({ "user": kid.user.trim(), "password": kid.password, "client": "rahmen" }))?;
    let sid = r.get("sessionId").and_then(|s| s.as_str()).ok_or_else(|| anyhow!("WebUntis: keine Sitzung"))?;
    Ok(Session {
        cookie: format!("JSESSIONID={sid}; schoolname=\"_{}\"", base64(kid.school.trim())),
        host,
        school: kid.school.trim().to_string(),
        person_type: r.get("personType").and_then(|v| v.as_i64()).unwrap_or(0),
        person_id: r.get("personId").and_then(|v| v.as_i64()).unwrap_or(0),
        klasse_id: r.get("klasseId").and_then(|v| v.as_i64()).unwrap_or(0),
    })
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

    /// The homework interface of the WebUntis web app.
    pub fn homework(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<Homework>> {
        let url = format!("https://{}/WebUntis/api/homeworks/lessons?startDate={}&endDate={}", self.host, to_int(from), to_int(to));
        let resp = super::agent().get(&url).header("Cookie", &self.cookie).header("Accept", "application/json").call().map_err(|e| anyhow!("{e}"))?;
        if !resp.status().is_success() {
            bail!("HTTP {}", resp.status().as_u16());
        }
        let v: Value = resp.into_body().read_json().map_err(|e| anyhow!("unverständlich: {e}"))?;
        Ok(map_homework(&v))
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
            _ => bail!("Dieser Zugang hat keinen eigenen Stundenplan (Elternzugang?). Bitte Typ und Id des Kindes eintragen."),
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

/// Everything for one child between two dates.
pub fn fetch(kid: &UntisKid, from: NaiveDate, to: NaiveDate) -> Result<KidData> {
    let s = login(kid)?;
    let result = (|| -> Result<KidData> {
        let grid = s.timegrid().unwrap_or_default();
        let (mut t, mut id) = s.element_for(kid)?;
        let raw = match s.timetable(t, id, from, to) {
            Ok(r) => r,
            // a student login without the right to its own plan: the class's plan
            Err(e) if t == 5 && kid.element_type == 0 && s.klasse_id != 0 => {
                tracing::info!("Untis {}: {e}; nehme den Klassenplan", kid.name);
                (t, id) = (1, s.klasse_id);
                s.timetable(t, id, from, to)?
            }
            Err(e) => return Err(e),
        };
        let periods = map_periods(&raw, &grid);
        let (homework, homework_error) = match s.homework(from, to) {
            Ok(h) => (h, None),
            Err(e) => (vec![], Some(e.to_string())),
        };
        Ok(KidData { from, to, element: (t, id), periods, homework, homework_error })
    })();
    s.logout();
    result
}

/// For the settings page: logs in, fetches today, says what it found.
pub fn test(kid: &UntisKid, today: NaiveDate) -> Result<String> {
    let s = login(kid)?;
    let who = match s.person_type {
        5 => "Schüler",
        2 => "Lehrkraft",
        12 => "Eltern",
        _ => "Zugang",
    };
    let result = (|| -> Result<String> {
        let (t, id) = s.element_for(kid)?;
        let grid = s.timegrid().unwrap_or_default();
        let week_end = today + chrono::Duration::days(6);
        let raw = s.timetable(t, id, today, week_end)?;
        let periods = map_periods(&raw, &grid);
        let today_n = periods.iter().filter(|p| p.date == today).count();
        let hw = s.homework(today, week_end).map(|h| format!("{} Hausaufgaben", h.len())).unwrap_or_else(|e| format!("Hausaufgaben nicht abrufbar ({e})"));
        Ok(format!(
            "Angemeldet als {who} (Id {}), Stundenplan von {} {id}: heute {today_n} Stunden, diese Woche {} · {hw}",
            s.person_id,
            match t {
                1 => "Klasse",
                5 => "Schüler",
                2 => "Lehrkraft",
                _ => "Element",
            },
            periods.len()
        ))
    })();
    s.logout();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn maps_homework() {
        let v = json!({"data":{"homeworks":[{"id":1,"lessonId":7,"date":20261221,"dueDate":20261223,"text":"S. 42 Nr. 3","completed":false}],"lessons":[{"id":7,"subject":"M"}]}});
        let h = map_homework(&v);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].subject, "M");
        assert_eq!(h[0].due, NaiveDate::from_ymd_opt(2026, 12, 23).unwrap());
    }

    #[test]
    fn base64_matches() {
        assert_eq!(base64("gym-musterstadt"), "Z3ltLW11c3RlcnN0YWR0");
    }
}
