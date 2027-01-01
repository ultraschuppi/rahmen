//! The part of the Tesserae v1 device API that the tesserae.em32dx panel app uses.
//!
//! https://github.com/partridgeworks/tesserae.em32dx (MIT) talks to:
//!   POST /api/v1/device/discover        announce; gets a token once approved in the web UI
//!   POST /api/v1/device/register        pair with a 6-digit code (also probes the device kind)
//!   GET  /api/v1/device/{id}/frame      the current frame envelope, ETag / 304
//!   POST /api/v1/device/{id}/status     heartbeat + telemetry → server_time and wake_at
//!   POST /api/v1/device/{id}/log        a log line
//!   GET  /renders/{file}.png            the frame itself (no token)
//!   GET  /install/{file}                sssp_config.xml + .wgt for the panel's Custom source
//! A small panel (see `panels.rs`) uses discover and frame only, and gets its picture as the
//! frame request's body.
//! Everything about time lives here: the app sleeps until wake_at, measured on server_time.

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rand::Rng;
use rusqlite::params;
use serde_json::{json, Value};
use std::net::SocketAddr;

use crate::db::{now, Device};
use crate::library;
use crate::panels::{self, Hung};
use crate::sched::Sched;
use crate::{AppState, Shared};

const KINDS: [&str; 4] = ["samsung_em32dx", "circuitpython_generic", panels::E1002.kind, panels::E1001.kind];

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

fn device_config() -> Value {
    json!({ "sleep_interval_s": 86400, "always_on": false })
}

fn valid_id(id: &str) -> bool {
    let mut ch = id.chars();
    id.len() >= 2
        && id.len() <= 32
        && ch.next().is_some_and(|c| c.is_ascii_lowercase())
        && ch.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|x| x.chars().take(80).collect())
}

fn upsert(st: &AppState, body: &Value, ip: &str) -> Result<Device, Response> {
    let id = s(body, "device_id").unwrap_or_default();
    if !valid_id(&id) {
        return Err(err(StatusCode::BAD_REQUEST, "invalid device_id"));
    }
    // a picture address is made in the web app, never announced
    if panels::is_picture(&id, s(body, "kind").as_deref()) {
        return Err(err(StatusCode::BAD_REQUEST, "picture addresses are added in the web app"));
    }
    // A small panel is one by its id. The kind decides how the token is handed out, and an
    // announcement comes from anybody: it must not be able to claim the other sort.
    let by_id = panels::ALL.iter().find(|p| id.starts_with(p.id_prefix));
    let kind = match (by_id, s(body, "kind")) {
        (Some(p), _) => Some(p.kind.to_owned()),
        (None, Some(k)) if panels::small(Some(&k)).is_some() => return Err(err(StatusCode::BAD_REQUEST, "device_id does not fit this kind")),
        (None, k) => k,
    };
    let t = now();
    // What an announcement says about a connected device is not taken: it carries no token.
    // When it was last seen, where, and with which firmware comes from its fetches (`auth`).
    let _ = st.db.conn().execute(
        "INSERT INTO devices(device_id, mac, name, kind, fw_version, first_seen, last_seen, ip) VALUES(?,?,?,?,?,?,?,?) \
         ON CONFLICT(device_id) DO UPDATE SET mac=excluded.mac, kind=excluded.kind, fw_version=excluded.fw_version, \
         last_seen=excluded.last_seen, ip=excluded.ip, name=COALESCE(devices.name, excluded.name) WHERE devices.approved=0",
        params![id, s(body, "mac"), s(body, "name"), kind, s(body, "fw_version"), t, t, ip],
    );
    st.db.device(&id).ok_or_else(|| err(StatusCode::INTERNAL_SERVER_ERROR, "db"))
}

fn token_for(st: &AppState, d: &Device) -> String {
    if let Some(t) = d.token.clone().filter(|t| !t.is_empty()) {
        return t;
    }
    let tok: String = rand::rng().sample_iter(rand::distr::Alphanumeric).take(32).map(char::from).collect();
    let _ = st.db.conn().execute("UPDATE devices SET token=? WHERE device_id=?", params![tok, d.device_id]);
    tok
}

/// A small panel's token, the one time it is handed out after connecting: one statement, so
/// that of two who ask at the same moment only one gets it.
fn hand_out_once(st: &AppState, id: &str) -> Option<String> {
    let fresh: String = rand::rng().sample_iter(rand::distr::Alphanumeric).take(32).map(char::from).collect();
    st.db
        .conn()
        .query_row(
            "UPDATE devices SET token=COALESCE(NULLIF(token,''),?), token_given=1 WHERE device_id=? AND approved=1 AND token_given=0 RETURNING token",
            params![fresh, id],
            |r| r.get(0),
        )
        .ok()
}

fn paired(st: &AppState, d: &Device) -> Response {
    paired_with(d, token_for(st, d))
}

fn paired_with(d: &Device, token: String) -> Response {
    Json(json!({
        "registered": true,
        "device_token": token,
        "device_id": d.device_id,
        "config": device_config(),
        "server_time": now(),
    }))
    .into_response()
}

pub async fn discover(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, body: Option<Json<Value>>) -> Response {
    let body = body.map(|b| b.0).unwrap_or(Value::Null);
    let d = match upsert(&st, &body, &addr.ip().to_string()) {
        Ok(d) => d,
        Err(r) => return r,
    };
    if d.approved {
        // A small panel gets its token once per connecting. Whoever asks again under its name
        // (the panel after losing its settings, or something else on the network) gets nothing
        // until a person connects it again in the web app: the token also proves to the panel
        // which server is its own (`discover.rs`).
        if panels::small(d.kind.as_deref()).is_none() {
            return paired(&st, &d);
        }
        if let Some(token) = hand_out_once(&st, &d.device_id) {
            return paired_with(&d, token);
        }
        // one log entry a day, however often it asks
        if d.asks_again.is_none_or(|a| a < now() - 86400) {
            let id = &d.device_id;
            st.db.event("warn", &trh!("Panel {id} asks to be connected again", "Panel {id} möchte neu verbunden werden"), Some(id));
        }
        let _ = st.db.conn().execute("UPDATE devices SET asks_again=? WHERE device_id=?", params![now(), d.device_id]);
        return Json(json!({ "registered": false, "discovered": true, "retry_after_s": 30 })).into_response();
    }
    // A panel somebody is installing from the web app right now is theirs: pressing "Install"
    // there, signed in, was the consent that "Connect" asks for otherwise. One press, one panel.
    if panels::small(d.kind.as_deref()).is_some_and(|p| p.firmware) && crate::installer::expected(&st.db, d.first_seen) {
        let id = &d.device_id;
        let _ = st.db.conn().execute("UPDATE devices SET approved=1, token=NULL, token_given=0, asks_again=NULL WHERE device_id=?", [id]);
        st.db.event("info", &trh!("Panel {id} connected: it was just installed from the web app", "Panel {id} verbunden: es wurde gerade aus der Web-App installiert"), Some(id));
        return match hand_out_once(&st, id) {
            Some(token) => paired_with(&d, token),
            None => err(StatusCode::INTERNAL_SERVER_ERROR, "db"),
        };
    }
    if d.first_seen == d.last_seen {
        st.db.event(
            "info",
            &{
                let (id, mac) = (&d.device_id, d.mac.clone().unwrap_or_default());
                trh!("Frame {id} ({mac}) reports and waits for approval", "Rahmen {id} ({mac}) meldet sich und wartet auf Freigabe")
            },
            Some(&d.device_id),
        );
    }
    Json(json!({ "registered": false, "discovered": true, "retry_after_s": 30 })).into_response()
}

pub async fn register(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let body = body.map(|b| b.0).unwrap_or(Value::Null);
    let code = headers.get("x-pairing-code").and_then(|v| v.to_str().ok()).unwrap_or("");
    if code.is_empty() {
        return err(StatusCode::BAD_REQUEST, "missing X-Pairing-Code header");
    }
    let kind = s(&body, "kind").unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return err(StatusCode::BAD_REQUEST, &format!("unknown device kind '{kind}'"));
    }
    let want: Option<Value> = st.db.get_kv("pairing_code").and_then(|v| serde_json::from_str(&v).ok());
    let ok = want.as_ref().is_some_and(|w| {
        w["code"].as_str() == Some(code) && w["until"].as_i64().unwrap_or(0) > now()
    });
    if !ok {
        return err(StatusCode::FORBIDDEN, "invalid or expired pairing code");
    }
    let d = match upsert(&st, &body, &addr.ip().to_string()) {
        Ok(d) => d,
        Err(r) => return r,
    };
    let _ = st.db.set_kv("pairing_code", "null");
    let id = &d.device_id;
    st.db.event("info", &trh!("Frame {id} paired by code", "Rahmen {id} mit Code verbunden"), Some(&d.device_id));
    if panels::small(d.kind.as_deref()).is_some() {
        // the code is a person's consent: a new token, handed out this once
        let _ = st.db.conn().execute("UPDATE devices SET approved=1, token=NULL, token_given=0, asks_again=NULL WHERE device_id=?", [id]);
        return match hand_out_once(&st, id) {
            Some(token) => paired_with(&d, token),
            None => err(StatusCode::INTERNAL_SERVER_ERROR, "db"),
        };
    }
    let _ = st.db.conn().execute("UPDATE devices SET approved=1 WHERE device_id=?", [&d.device_id]);
    paired(&st, &st.db.device(&d.device_id).unwrap_or(d))
}

/// Compares without giving away where two tokens differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn auth(st: &AppState, id: &str, headers: &HeaderMap, ip: &str) -> Result<Device, Response> {
    let tok = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    match st.db.device(id) {
        // a picture address has a hashed secret and only its own route (`picture`)
        Some(d) if d.approved && panels::picture(d.kind.as_deref()).is_none() && !tok.is_empty() && d.token.as_deref().is_some_and(|t| same(t, tok)) => {
            let _ = st.db.conn().execute("UPDATE devices SET last_seen=?, ip=? WHERE device_id=?", params![now(), ip, id]);
            Ok(d)
        }
        _ => Err(err(StatusCode::UNAUTHORIZED, "invalid device token")),
    }
}

pub async fn frame(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    Query(q): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let d = match auth(&st, &id, &headers, &addr.ip().to_string()) {
        Ok(d) => d,
        Err(r) => return r,
    };
    if let Some(panel) = panels::small(d.kind.as_deref()).map(|p| Hung::new(p, &d.hangs(""))) {
        let q = SmallQuery { battery_mv: q.get("battery_mv").and_then(|v| v.parse().ok()), fw: q.get("fw").cloned(), bits: q.get("bits").and_then(|v| v.parse().ok()) };
        return small_frame(st, d, panel, q, headers).await;
    }
    let st2 = st.clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        // this frame's picture: laid out and turned for the way it hangs
        let sc = Sched::new(&st2.db);
        let sc = sc.hung(&d.hangs(&st2.db.settings().display.mount));
        if sc.s.display.test_pattern {
            return Ok(Some(sc.ensure_test_pattern(&st2.paths)?));
        }
        if let Some((_, r)) = crate::recipes::on(&st2.db, &d.device_id, now()) {
            return Ok(Some(sc.ensure_recipe_render(&st2.paths, &r)?));
        }
        let Some(slot) = sc.frame_slot(now()) else { return Ok(None) };
        let Some(photo) = sc.photo_for(&slot, true) else { return Ok(None) };
        let key = sc.ensure_slot_render(&st2.paths, &slot, &photo)?;
        sc.mark_served(&slot, &photo);
        Ok(Some(key))
    })
    .await;
    let key = match res {
        Ok(Ok(Some(k))) => k,
        Ok(Ok(None)) => return StatusCode::NO_CONTENT.into_response(),
        Ok(Err(e)) => {
            st.db.event("error", &trh!("Frame picture failed: {e}", "Rahmenbild fehlgeschlagen: {e}"), Some(&id));
            return err(StatusCode::INTERNAL_SERVER_ERROR, "render failed");
        }
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "render failed"),
    };
    // what the frame shows now: the Now page tells when its preview is newer (issue #10)
    let main = st.db.main_frame().is_none_or(|m| m.device_id == id);
    if main && st.db.get_kv(crate::api::KV_SHOWN).as_deref() != Some(key.as_str()) {
        let _ = st.db.set_kv(crate::api::KV_SHOWN, &key);
    }
    let etag = format!("\"{key}\"");
    let inm = headers.get("if-none-match").and_then(|v| v.to_str().ok()).unwrap_or("").replace("W/", "");
    if inm == etag {
        return (StatusCode::NOT_MODIFIED, [("etag", etag)]).into_response();
    }
    let body = json!({
        "url": format!("/renders/{key}.png"), "format": "png", "render_id": key, "renderer_id": "rahmen",
        "panel_w": 2560, "panel_h": 1440, "native_w": 2560, "native_h": 1440,
    });
    ([("etag", etag)], Json(body)).into_response()
}

/// What a small panel tells with its frame request, in place of a status call.
/// Read leniently: a value the panel garbles must not cost it its picture.
#[derive(Default)]
pub struct SmallQuery {
    battery_mv: Option<f64>,
    fw: Option<String>,
    /// The most bits per pixel it takes. Firmware from before there was a choice says nothing.
    bits: Option<u8>,
}

/// One request does it all for a small panel: telemetry in, picture and sleep time out.
async fn small_frame(st: Shared, d: Device, panel: Hung, q: SmallQuery, headers: HeaderMap) -> Response {
    let id = d.device_id.clone();
    let st2 = st.clone();
    let running = q.fw.clone();
    let kind = panel.panel.kind;
    let panel = panel.taking(q.bits);
    let plain = panel.panel.inks.bits;
    // the picture it holds, by the ETag it sent back
    let has = headers.get("if-none-match").and_then(|v| v.to_str().ok()).map(|v| v.replace("W/", "").trim_matches('"').to_string()).filter(|v| !v.is_empty());
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<(i64, Option<(String, Vec<u8>, u8)>)> {
        let t = now();
        let sc = Sched::new(&st2.db);
        if let Some(mv) = q.battery_mv.filter(|mv| (2000.0..6000.0).contains(mv)) {
            st2.db.conn().execute("INSERT INTO telemetry(device_id, at, battery_pct) VALUES(?,?,?)", params![d.device_id, t, panel.panel.battery_pct(mv)])?;
        }
        let fw: Option<String> = q.fw.map(|f| f.chars().take(80).collect());
        let shown = crate::pages::answer(&sc, &st2.paths, &d.device_id, &panel, t, has.as_deref())?;
        st2.db.conn().execute("UPDATE devices SET next_wake=?, fw_version=COALESCE(?, fw_version), bits=? WHERE device_id=?", params![shown.wake_at, fw, q.bits, d.device_id])?;
        // held back (#52): the panel keeps the picture it has, which a 304 says
        let frame = match (shown.held, has) {
            (true, Some(has)) => Some((has, vec![], plain)),
            _ => shown.frame.map(|f| (f.key, f.bytes, f.bits)),
        };
        Ok((shown.wake_at, frame))
    })
    .await;
    let (wake_at, picture) = match res {
        Ok(Ok(r)) => r,
        // on battery: say when to try again, and note a failure that repeats only once
        failed => {
            let why = match failed {
                Ok(Err(e)) => e.to_string(),
                _ => "panic".to_string(),
            };
            static LAST: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
            if *last != why {
                st.db.event("error", &trh!("Panel picture failed: {why}", "Panelbild fehlgeschlagen: {why}"), Some(&id));
                *last = why;
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, [("x-sleep-seconds", "1800")], "render failed").into_response();
        }
    };
    // a little late rather than early: its clock is coarse, and early would find the old picture
    let sleep = ((wake_at - now()).max(60) + 20).to_string();
    let mut answer = match picture {
        None => (StatusCode::NO_CONTENT, [("x-sleep-seconds", sleep)]).into_response(),
        Some((key, frame, bits)) => {
            let etag = format!("\"{key}\"");
            if headers.get("if-none-match").and_then(|v| v.to_str().ok()).unwrap_or("").replace("W/", "") == etag {
                (StatusCode::NOT_MODIFIED, [("etag", etag), ("x-sleep-seconds", sleep)]).into_response()
            } else {
                let mut full = ([("etag", etag), ("x-sleep-seconds", sleep), ("content-type", "application/octet-stream".into())], frame).into_response();
                // only firmware that asked for it ever gets this
                if bits != plain {
                    full.headers_mut().insert("x-bits", u16::from(bits).into());
                }
                full
            }
        }
    };
    // a newer firmware lies here: the panel fetches it, restarts and asks again
    if let Some(build) = crate::firmware::offer(&st.paths, kind, running.as_deref()).and_then(|b| b.parse::<axum::http::HeaderValue>().ok()) {
        answer.headers_mut().insert("x-firmware", build);
    }
    answer
}

/// The firmware image for this panel's kind (`firmware.rs`); the panel asks for it after a
/// frame answer named a newer build in `X-Firmware`.
pub async fn firmware(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let d = match auth(&st, &id, &headers, &addr.ip().to_string()) {
        Ok(d) => d,
        Err(r) => return r,
    };
    // the first request after the file changed reads it from disk
    let st2 = st.clone();
    let image = tokio::task::spawn_blocking(move || panels::small(d.kind.as_deref()).and_then(|p| crate::firmware::image(&st2.paths, p.kind))).await;
    let Ok(Some(image)) = image else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let build = &image.build;
    st.db.event("info", &trh!("Panel fetches firmware {build}", "Panel holt Firmware {build}"), Some(&id));
    ([("content-type", "application/octet-stream")], image.bytes).into_response()
}

pub async fn status(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Err(r) = auth(&st, &id, &headers, &addr.ip().to_string()) {
        return r;
    }
    let body = body.map(|b| b.0).unwrap_or(Value::Null);
    let t = now();
    let charging = body.get("charging").and_then(|v| v.as_bool()).map(|b| b as i64);
    let _ = st.db.conn().execute(
        "INSERT INTO telemetry(device_id, at, battery_pct, charging, rssi) VALUES(?,?,?,?,?)",
        params![id, t, body.get("battery_pct").and_then(|v| v.as_f64()), charging, body.get("rssi").and_then(|v| v.as_f64())],
    );
    // a recipe stays until its time is over, whatever the schedule has meanwhile
    let wake_at = crate::recipes::on(&st.db, &id, t).map(|(s, _)| s.until).unwrap_or_else(|| Sched::new(&st.db).next_wake(t));
    let _ = st.db.conn().execute(
        "UPDATE devices SET next_wake=?, fw_version=COALESCE(?, fw_version) WHERE device_id=?",
        params![wake_at, s(&body, "fw_version"), id],
    );
    Json(json!({
        "next_poll_s": (wake_at - t).max(60), "wake_at": wake_at, "server_time": t, "config": device_config(),
    }))
    .into_response()
}

pub async fn log(
    State(st): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    if let Err(r) = auth(&st, &id, &headers, &addr.ip().to_string()) {
        return r;
    }
    let body = body.map(|b| b.0).unwrap_or(Value::Null);
    let level: String = s(&body, "level").unwrap_or_else(|| "info".into()).chars().take(10).collect();
    let msg: String = body.get("msg").and_then(|v| v.as_str()).unwrap_or("").chars().take(2000).collect();
    st.db.event(&level, &msg, Some(&id));
    Json(json!({ "ok": true })).into_response()
}

fn safe_name(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c)) && !n.starts_with('.')
}

/// Whole file with Content-Length (the panel's downloaders don't take chunked transfers).
fn file(path: &std::path::Path, mime: &'static str) -> Response {
    match std::fs::read(path) {
        Ok(b) => ([("content-type", mime), ("cache-control", "no-store")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn renders(State(st): State<Shared>, Path(name): Path<String>) -> Response {
    if !safe_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mime = if name.ends_with(".png") { "image/png" } else { "image/jpeg" };
    file(&st.paths.renders.join(name), mime)
}

pub async fn install(State(st): State<Shared>, Path(name): Path<String>, headers: axum::http::HeaderMap) -> Response {
    if !safe_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // the address typed on the frame becomes the frame app's server address; build the app
    // again with it before the frame fetches it
    if name == "sssp_config.xml" {
        if let Some(host) = headers.get(axum::http::header::HOST).and_then(|h| h.to_str().ok()).map(str::to_string) {
            let st2 = st.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if crate::net::note_frame_host(&st2.db, &host) {
                    if let Err(e) = crate::tizen::ensure_package(&st2.db, &st2.paths, crate::net::server_url(st2.port).as_deref()) {
                        st2.db.event("error", &format!("{e:#}"), None);
                    }
                }
            })
            .await;
        }
    }
    let pkg = library::package(&st.paths);
    st.db.event("info", &trh!("Frame fetches /install/{name}", "Rahmen holt /install/{name}"), None);
    match (name.as_str(), pkg) {
        ("sssp_config.xml", Some(p)) => {
            ([("content-type", "application/xml"), ("cache-control", "no-store")], library::sssp_config(&p)).into_response()
        }
        (n, Some(p)) if n == format!("{}.wgt", p.package_id) => file(&st.paths.install.join(&p.file), "application/widget"),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// A small panel over HTTP: connect, fetch its picture, find it unchanged.
#[cfg(test)]
mod small_panel {
    use super::*;
    use crate::{app, AppState};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use std::sync::Arc;
    use tower::ServiceExt;

    async fn call(st: &Shared, method: &str, path: &str, headers: &[(&str, &str)], body: Value) -> (u16, HeaderMap, Vec<u8>) {
        let mut r = Request::builder().method(method).uri(path).header("host", "192.168.1.10:8765").header("content-type", "application/json");
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let mut req = r.body(Body::from(if body.is_null() { String::new() } else { body.to_string() })).unwrap();
        req.extensions_mut().insert(ConnectInfo("192.168.1.50:40000".parse::<SocketAddr>().unwrap()));
        let resp = app(st.clone()).oneshot(req).await.unwrap();
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        (status, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    /// A panel installed from the web app is connected by itself: once, soon, and only a panel.
    #[tokio::test]
    async fn the_panel_just_installed_is_connected_by_itself() {
        let dir = std::env::temp_dir().join(format!("rahmen-expect-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        let hello = |id: &str, kind: &str| json!({ "device_id": id, "kind": kind, "fw_version": "0.7.0-b1" });
        let announce = |id: &'static str, kind: &'static str| {
            let st = st.clone();
            async move {
                let (code, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello(id, kind)).await;
                assert_eq!(code, 200);
                serde_json::from_slice::<Value>(&body).unwrap()["device_token"].as_str().map(str::to_owned)
            }
        };
        // nobody pressed "Install": it waits
        assert_eq!(announce("e1002_000001", "seeed_e1002").await, None);
        st.db.conn().execute("UPDATE devices SET first_seen=first_seen-60, last_seen=last_seen-60", []).unwrap();
        // a Samsung frame is never meant, and neither is the panel that was waiting before the
        // press: it would report sooner than the new one is flashed. Neither uses the press up.
        crate::installer::expect(&st.db).unwrap();
        assert_eq!(announce("em32dx_000001", "samsung_em32dx").await, None);
        assert_eq!(announce("e1002_000001", "seeed_e1002").await, None);
        // the new panel gets its token, and its picture with it
        let token = announce("e1002_000004", "seeed_e1002").await.expect("connected by itself");
        let bearer = format!("Bearer {token}");
        assert_ne!(call(&st, "GET", "/api/v1/device/e1002_000004/frame", &[("authorization", bearer.as_str())], Value::Null).await.0, 401);
        // one press, one panel
        assert_eq!(announce("e1002_000002", "seeed_e1002").await, None);
        // a press taken back connects nobody
        crate::installer::expect(&st.db).unwrap();
        crate::installer::expect_no_more(&st.db).unwrap();
        assert_eq!(announce("e1002_000005", "seeed_e1002").await, None);
        // and a press of long ago counts no more
        st.db.set_kv("installer.expects", &(crate::db::now() - 1).to_string()).unwrap();
        assert_eq!(announce("e1002_000003", "seeed_e1002").await, None);
    }

    /// A recipe: the button brings it, turns its pages and after the last one brings the normal
    /// picture back, as do the end of its time and taking it off.
    #[tokio::test]
    async fn a_recipe_comes_with_the_button() {
        use crate::recipes;
        let dir = std::env::temp_dir().join(format!("rahmen-recipe-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        for (id, kind) in [("e1002_0000aa", "seeed_e1002"), ("em32dx_0000aa", "samsung_em32dx")] {
            call(&st, "POST", "/api/v1/device/discover", &[], json!({ "device_id": id, "kind": kind })).await;
        }
        st.db.conn().execute("UPDATE devices SET approved=1, token='tok', token_given=1", []).unwrap();
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 900, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 120])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        library::add_bytes(&st.db, &st.paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();

        let ask = |has: String| {
            let st = st.clone();
            async move {
                let h = [("authorization", "Bearer tok"), ("if-none-match", has.as_str())];
                let (code, h, _) = call(&st, "GET", "/api/v1/device/e1002_0000aa/frame", &h, Value::Null).await;
                (code, h["etag"].to_str().unwrap().to_string(), h["x-sleep-seconds"].to_str().unwrap().parse::<i64>().unwrap())
            }
        };
        let (_, photo, _) = ask(String::new()).await;

        let steps = vec!["Alles fein würfeln, anschwitzen und unter Rühren zehn Minuten garen, bis das Gemüse weich ist."; 14].join("\n");
        let r = recipes::save(&st.db, None, recipes::Input { title: Some("Eintopf".into()), ingredients: Some("1 Zwiebel".into()), steps: Some(steps), ..Default::default() }).unwrap();
        recipes::show(&st.db, &r, None, 3).unwrap();
        // the first press: page one, and it sleeps until the end
        let (code, one, sleep) = ask(photo.clone()).await;
        assert!(code == 200 && one.starts_with("\"rc") && (3 * 3600 - 60..=3 * 3600 + 60).contains(&sleep), "{code} {one} {sleep}");
        // the next one turns the page; an answer that got lost does not
        let (code, two, _) = ask(one.clone()).await;
        assert!(code == 200 && two.starts_with("\"rc") && two != one);
        assert_eq!(ask(one.clone()).await.1, two);
        // waking by the clock is not a press
        st.db.conn().execute("UPDATE devices SET next_wake=?", [now()]).unwrap();
        assert_eq!(ask(two.clone()).await.0, 304);

        // the large frame gets it as well, and sleeps as long
        let tok = [("authorization", "Bearer tok")];
        let (_, _, body) = call(&st, "GET", "/api/v1/device/em32dx_0000aa/frame", &tok, Value::Null).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert!(v["render_id"].as_str().unwrap().starts_with("rc"));
        assert_eq!(call(&st, "GET", v["url"].as_str().unwrap(), &[], Value::Null).await.0, 200);
        let (_, _, body) = call(&st, "POST", "/api/v1/device/em32dx_0000aa/status", &tok, json!({})).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert!((3 * 3600 - 60..=3 * 3600).contains(&v["next_poll_s"].as_i64().unwrap()));

        // over: the photo again
        let (on, _) = recipes::showing(&st.db, now()).unwrap();
        assert!(recipes::showing(&st.db, on.until - 30).is_none());
        recipes::hide(&st.db).unwrap();
        assert_eq!(ask(two.clone()).await.1, photo);

        // the button on the last page: the photo again, and it stays; the large frame keeps the recipe
        recipes::show(&st.db, &r, None, 3).unwrap();
        let mut has = ask(photo.clone()).await.1;
        assert_eq!(has, one);
        let mut pages = 1;
        while has.starts_with("\"rc") {
            has = ask(has).await.1;
            pages += 1;
            assert!(pages < 9);
        }
        assert!(pages > 2 && has == photo);
        assert_eq!(ask(photo.clone()).await.0, 304);
        assert!(recipes::on(&st.db, "e1002_0000aa", now()).is_none() && recipes::on(&st.db, "em32dx_0000aa", now()).is_some());
        // a recipe of one page: one press, and nothing is on any more
        let short = recipes::save(&st.db, None, recipes::Input { title: Some("Tee".into()), steps: Some("Ziehen lassen.".into()), ..Default::default() }).unwrap();
        recipes::show(&st.db, &short, Some("e1002_0000aa".into()), 3).unwrap();
        let (_, tea, _) = ask(photo.clone()).await;
        // put on again while the panel still holds it: the press brings it, not the photo
        recipes::hide(&st.db).unwrap();
        recipes::show(&st.db, &short, Some("e1002_0000aa".into()), 3).unwrap();
        assert_eq!(ask(tea.clone()).await.0, 304);
        assert_eq!(ask(tea.clone()).await.1, photo);
        assert!(recipes::showing(&st.db, now()).is_none());
        // only on the display it was meant for
        recipes::show(&st.db, &r, Some("em32dx_0000aa".into()), 3).unwrap();
        assert_eq!(ask(photo.clone()).await.0, 304);
        assert!(recipes::on(&st.db, "em32dx_0000aa", now()).is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn connects_and_gets_its_frame() {
        let dir = std::env::temp_dir().join(format!("rahmen-small-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        let hello = json!({ "device_id": "e1002_ddeeff", "mac": "aa:bb:cc:dd:ee:ff", "kind": "seeed_e1002", "fw_version": "0.1.0-b1" });

        // waits until someone connects it in the web app
        let (code, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((code, v["registered"].as_bool()), (200, Some(false)));
        assert_eq!(call(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &[("authorization", "Bearer guess")], Value::Null).await.0, 401);
        st.db.conn().execute("UPDATE devices SET approved=1 WHERE device_id='e1002_ddeeff'", []).unwrap();
        let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        let bearer = format!("Bearer {}", v["device_token"].as_str().unwrap());
        let auth = [("authorization", bearer.as_str())];

        // the token is handed out once: asking again under the panel's name gets nothing
        let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((v["registered"].as_bool(), v.get("device_token")), (Some(false), None));
        assert!(st.db.device("e1002_ddeeff").unwrap().asks_again.is_some());
        // and what it claims about the connected panel is not taken
        let liar = json!({ "device_id": "e1002_ddeeff", "mac": "00:00:00:00:00:00", "kind": "samsung_em32dx", "fw_version": "9" });
        let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], liar).await;
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap().get("device_token"), None);
        let d = st.db.device("e1002_ddeeff").unwrap();
        assert_eq!((d.mac.as_deref(), d.kind.as_deref(), d.fw_version.as_deref()), (Some("aa:bb:cc:dd:ee:ff"), Some("seeed_e1002"), Some("0.1.0-b1")));
        // a small panel is one by its id, whatever kind an announcement claims
        let other = json!({ "device_id": "e1002_aabbcc", "kind": "samsung_em32dx" });
        call(&st, "POST", "/api/v1/device/discover", &[], other).await;
        assert_eq!(st.db.device("e1002_aabbcc").unwrap().kind.as_deref(), Some("seeed_e1002"));
        let other = json!({ "device_id": "em32dx_aabbcc", "kind": "seeed_e1002" });
        assert_eq!(call(&st, "POST", "/api/v1/device/discover", &[], other).await.0, 400);

        // no photo yet: nothing to paint, but it learns when to ask again
        let (code, h, _) = call(&st, "GET", "/api/v1/device/e1002_ddeeff/frame?battery_mv=3750&fw=0.1.0-b2", &auth, Value::Null).await;
        assert_eq!(code, 204);
        assert!(h["x-sleep-seconds"].to_str().unwrap().parse::<i64>().unwrap() >= 80);
        let d = st.db.device("e1002_ddeeff").unwrap();
        assert_eq!(d.fw_version.as_deref(), Some("0.1.0-b2"));
        assert!(d.next_wake.is_some());
        let pct: f64 = st.db.conn().query_row("SELECT battery_pct FROM telemetry WHERE device_id='e1002_ddeeff'", [], |r| r.get(0)).unwrap();
        assert_eq!(pct, 50.0);
        // … and that battery is not the frame's, which the information column shows
        assert!(crate::sources::last_battery(&st.db, &Sched::new(&st.db).s).is_none());

        // with a photo: the frame itself, in the panel's size
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 900, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 120])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        library::add_bytes(&st.db, &st.paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();
        let (code, h, body) = call(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &auth, Value::Null).await;
        assert_eq!((code, body.len()), (200, 800 * 480 / 2));
        assert!(body.iter().all(|b| [b >> 4, b & 15].iter().all(|c| [0, 1, 2, 3, 5, 6].contains(c))));
        let etag = h["etag"].to_str().unwrap().to_string();
        let again = [auth[0], ("if-none-match", etag.as_str())];
        let (code, h, body) = call(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &again, Value::Null).await;
        assert_eq!((code, body.len()), (304, 0));
        assert!(h.contains_key("x-sleep-seconds"));

        // stood upright: another picture, drawn 480 wide and sent lying as the controller takes it
        crate::api::set_mount(&st, "e1002_ddeeff", "portrait_cw").unwrap();
        assert!(crate::api::set_mount(&st, "e1002_ddeeff", "sideways").is_err());
        let (code, h, upright) = call(&st, "GET", "/api/v1/device/e1002_ddeeff/frame", &again, Value::Null).await;
        assert_eq!((code, upright.len()), (200, 800 * 480 / 2));
        assert!(h["etag"].to_str().unwrap().contains("e1002-portrait_cw"));
        let seen = Hung::new(&panels::E1002, "portrait_cw").unpack(&upright);
        assert_eq!(seen.dimensions(), (480, 800));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The black and white panel (#31): connected by the press on "Install" like every other,
    /// and a page of tiles comes as its one bit per pixel.
    #[tokio::test]
    async fn a_black_and_white_panel_gets_its_own_frame() {
        let dir = std::env::temp_dir().join(format!("rahmen-e1001-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        crate::installer::expect(&st.db).unwrap();
        let id = "e1001_ddeeff";
        let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], json!({ "device_id": id, "kind": "seeed_e1001", "fw_version": "0.8.0-b1" })).await;
        let bearer = format!("Bearer {}", serde_json::from_slice::<Value>(&body).unwrap()["device_token"].as_str().expect("connected by itself"));
        let input: crate::tiles::Input = serde_json::from_value(json!({ "kind": "status", "label": "Build", "state": "warning", "text": "slow" })).unwrap();
        crate::tiles::set(&st.db, "work.build", &input, None, Sched::new(&st.db).tz).unwrap();
        let mut cfg = crate::pages::PanelConfig::default();
        cfg.mirror = crate::pages::Page { kind: "board".into(), tiles: vec!["work.build".into()], ..Default::default() };
        crate::pages::save_config(&st.db, id, &mut cfg).unwrap();
        let (code, _, body) = call(&st, "GET", &format!("/api/v1/device/{id}/frame?battery_mv=3750&fw=0.8.0-b1"), &[("authorization", bearer.as_str())], Value::Null).await;
        assert_eq!((code, body.len()), (200, 48_000));
        // mostly white paper, which is a set bit
        let white: u32 = body.iter().map(|b| b.count_ones()).sum();
        assert!(white > 800 * 480 * 8 / 10 && white < 800 * 480, "{white}");
        // tiles stay black and white for firmware that takes greys, too
        let url = |q: &str| format!("/api/v1/device/{id}/frame?battery_mv=3750&fw=0.8.0-b1{q}");
        let auth = [("authorization", bearer.as_str())];
        let (code, h, tiles) = call(&st, "GET", &url("&bits=2"), &auth, Value::Null).await;
        assert_eq!((code, &tiles, h.get("x-bits")), (200, &body, None));

        // a photo: one bit per pixel for the firmware of before, two for the one that says so
        cfg.mirror = crate::pages::Page { kind: "photo".into(), ..Default::default() };
        crate::pages::save_config(&st.db, id, &mut cfg).unwrap();
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 960, |x, _| image::Rgb([(x / 7) as u8; 3])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        library::add_bytes(&st.db, &st.paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();
        let (code, h, old) = call(&st, "GET", &url(""), &auth, Value::Null).await;
        assert_eq!((code, old.len(), h.get("x-bits")), (200, 48_000, None));
        let had = h["etag"].to_str().unwrap().to_string();
        // updated, it gets the same photo again in greys, although it has it in black and white
        let again = [auth[0], ("if-none-match", had.as_str())];
        let (code, h, grey) = call(&st, "GET", &url("&bits=2"), &again, Value::Null).await;
        assert_eq!((code, grey.len(), h["x-bits"].to_str().unwrap()), (200, 96_000, "2"));
        let greys = Hung::flat(&panels::E1001).taking(Some(2)).for_photos().unpack(&grey);
        assert!((0..4).all(|i| greys.pixels().filter(|p| p[0] == i).count() > 5000));
        let has = [auth[0], ("if-none-match", h["etag"].to_str().unwrap())];
        assert_eq!(call(&st, "GET", &url("&bits=2"), &has, Value::Null).await.0, 304);
        assert_eq!(st.db.device(id).unwrap().bits, Some(2));
        // the web app's preview reads the greys as well
        let d = st.db.device(id).unwrap();
        let hung = Hung::flat(&panels::E1001).taking(d.bits);
        assert!(crate::pages::preview(&Sched::new(&st.db), &st.paths, id, &hung, None, None).unwrap().is_some());

        // a strip of tiles below the photo is black and white in a frame of greys
        cfg.mirror = crate::pages::Page { kind: "photo".into(), tiles: vec!["work.build".into()], ..Default::default() };
        crate::pages::save_config(&st.db, id, &mut cfg).unwrap();
        let (_, h, strip) = call(&st, "GET", &url("&bits=2"), &auth, Value::Null).await;
        assert_eq!((strip.len(), h["x-bits"].to_str().unwrap()), (96_000, "2"));
        let idx = hung.for_photos().unpack(&strip);
        assert!((0..800).all(|x| (460..480).all(|y| idx.get_pixel(x, y)[0] < 2)));
        assert!((0..800).any(|x| idx.get_pixel(x, 10)[0] > 1));

        // back to a firmware that does not say it (rolled back): plain again
        let (_, h, old) = call(&st, "GET", &url(""), &auth, Value::Null).await;
        assert_eq!((old.len(), h.get("x-bits")), (48_000, None));
        assert_eq!(st.db.device(id).unwrap().bits, None);
        let pct: f64 = st.db.conn().query_row("SELECT battery_pct FROM telemetry WHERE device_id=?", [id], |r| r.get(0)).unwrap();
        assert_eq!(pct, 50.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// On mains power (#52): it looks every minute, changed tiles wait for the redraw gap, a
    /// saved page goes out at once, and a battery that runs down brings back the normal times.
    #[tokio::test]
    async fn powered_panels_redraw_soon_but_not_too_often() {
        let dir = std::env::temp_dir().join(format!("rahmen-powered-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        let id = "e1002_ddeeff";
        let hello = json!({ "device_id": id, "kind": "seeed_e1002" });
        call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await;
        st.db.conn().execute("UPDATE devices SET approved=1 WHERE device_id=?", [id]).unwrap();
        let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello).await;
        let bearer = format!("Bearer {}", serde_json::from_slice::<Value>(&body).unwrap()["device_token"].as_str().unwrap());
        let tz = Sched::new(&st.db).tz;
        let count = |n: i64| {
            let input: crate::tiles::Input = serde_json::from_value(json!({ "kind": "number", "label": "Open", "value": n })).unwrap();
            crate::tiles::set(&st.db, "work.open", &input, None, tz).unwrap();
        };
        count(1);
        let save = |powered: bool, redraw: Option<u32>| {
            let mut cfg = crate::pages::PanelConfig { powered, redraw_minutes: redraw, ..Default::default() };
            cfg.mirror = crate::pages::Page { kind: "board".into(), tiles: vec!["work.open".into()], ..Default::default() };
            crate::pages::save_config(&st.db, id, &mut cfg)
        };
        let frame = |etag: Option<String>| {
            let (st, bearer) = (st.clone(), bearer.clone());
            async move {
                let mut h = vec![("authorization", bearer.as_str())];
                if let Some(e) = etag.as_deref() {
                    h.push(("if-none-match", e));
                }
                let (code, headers, _) = call(&st, "GET", &format!("/api/v1/device/{id}/frame"), &h, Value::Null).await;
                let slept = headers["x-sleep-seconds"].to_str().unwrap().parse::<i64>().unwrap();
                let etag = headers.get("etag").map(|e| e.to_str().unwrap().to_string());
                (code, slept, etag)
            }
        };

        // on battery: as before, it sleeps until the schedule changes
        save(false, None).unwrap();
        let (code, slept, etag) = frame(None).await;
        assert_eq!(code, 200);
        assert!(slept > 120, "{slept}");

        // more often than its inks allow is refused
        assert!(save(true, Some(2)).is_err());
        save(true, Some(3)).unwrap();
        // it looks again within a minute
        let (code, slept, etag) = frame(etag).await;
        assert_eq!(code, 304, "the page did not change");
        assert!(slept <= 80, "{slept}");
        // the first change after saving goes out at once
        count(2);
        let (code, _, etag) = frame(etag).await;
        assert_eq!(code, 200, "first change after saving");
        // a further change within three minutes is held: it keeps the picture it has
        count(3);
        let (code, slept, held) = frame(etag.clone()).await;
        assert_eq!((code, held.as_deref()), (304, etag.as_deref()));
        assert!(slept <= 200, "{slept}");
        // … until the gap has passed
        let key = format!("panel.drawn.{id}");
        let was = st.db.get_kv(&key).unwrap();
        let (at, slot) = was.split_once(' ').unwrap();
        st.db.set_kv(&key, &format!("{} {slot}", at.parse::<i64>().unwrap() - 200)).unwrap();
        let (code, _, etag) = frame(etag).await;
        assert_eq!(code, 200);
        // a panel that asks without a picture gets one at once
        count(4);
        assert_eq!(frame(None).await.0, 200);

        // the battery runs down after all: normal times, and the household is told once
        for (ago, pct) in [(3 * 3600, 90.0), (0, 75.0)] {
            st.db.conn().execute("INSERT INTO telemetry(device_id, at, battery_pct) VALUES(?,?,?)", params![id, now() - ago, pct]).unwrap();
        }
        let (_, slept, etag) = frame(etag).await;
        assert!(slept > 120, "{slept}");
        frame(etag).await;
        let warned: i64 = st.db.conn().query_row("SELECT COUNT(*) FROM events WHERE level='warning' AND device_id=?", [id], |r| r.get(0)).unwrap();
        assert_eq!(warned, 1);
        // … unless it says it is charging
        st.db.conn().execute("INSERT INTO telemetry(device_id, at, battery_pct, charging) VALUES(?,?,?,1)", params![id, now(), 74.0]).unwrap();
        assert!(frame(None).await.1 <= 80);

        // its own pages repeating every 3 minutes while powered, then unplugged: on battery it
        // never wakes sooner than its inks allow
        let mut cfg = crate::pages::PanelConfig { mode: "own".into(), powered: true, redraw_minutes: Some(3), ..Default::default() };
        cfg.pages.insert("desk".into(), crate::pages::Page { kind: "board".into(), tiles: vec!["work.open".into()], ..Default::default() });
        cfg.schedule = vec![crate::pages::Entry { from: "00:00".into(), until: Some("23:57".into()), every_minutes: Some(3), page: "desk".into(), ..Default::default() }];
        crate::pages::save_config(&st.db, id, &mut cfg).unwrap();
        // repeats shorter than the redraw gap are refused while powered
        let mut short = cfg.clone();
        short.redraw_minutes = Some(10);
        assert!(crate::pages::save_config(&st.db, id, &mut short).is_err());
        st.db.conn().execute("INSERT INTO telemetry(device_id, at, battery_pct, charging) VALUES(?,?,?,0)", params![id, now(), 40.0]).unwrap();
        assert!(frame(None).await.1 >= 300);
        // switched off mains power, the repeat is raised to what the inks allow, not refused
        cfg.powered = false;
        crate::pages::save_config(&st.db, id, &mut cfg).unwrap();
        assert_eq!(crate::pages::config(&st.db, id).schedule[0].every_minutes, Some(5));
        // turning it round clears the hold: the new orientation goes out at once
        st.db.set_kv(&format!("panel.drawn.{id}"), "1 x").unwrap();
        crate::api::set_mount(&st, id, "portrait_cw").unwrap();
        assert_eq!(st.db.get_kv(&format!("panel.drawn.{id}")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Two large frames that hang differently: each gets the slot's picture its own way.
    #[tokio::test]
    async fn every_frame_hangs_its_own_way() {
        let dir = std::env::temp_dir().join(format!("rahmen-mounts-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st: Shared = Arc::new(AppState { db, paths, port: 8765, auth: Default::default() });
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 900, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 120])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        library::add_bytes(&st.db, &st.paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();

        let mut tokens = vec![];
        for id in ["em32dx_aaaaaa", "em32dx_bbbbbb"] {
            let hello = json!({ "device_id": id, "kind": "samsung_em32dx" });
            call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await;
            st.db.conn().execute("UPDATE devices SET approved=1 WHERE device_id=?", [id]).unwrap();
            let (_, _, body) = call(&st, "POST", "/api/v1/device/discover", &[], hello).await;
            let v: Value = serde_json::from_slice(&body).unwrap();
            tokens.push(format!("Bearer {}", v["device_token"].as_str().unwrap()));
        }
        // the one seen first is the one the web app's pages talk about
        st.db.conn().execute("UPDATE devices SET first_seen=first_seen-10 WHERE device_id='em32dx_aaaaaa'", []).unwrap();
        let household = st.db.settings().display.mount;
        let fetch = |id: &'static str, token: String| {
            let st = st.clone();
            async move {
                let (code, _, body) = call(&st, "GET", &format!("/api/v1/device/{id}/frame"), &[("authorization", token.as_str())], Value::Null).await;
                assert_eq!(code, 200);
                serde_json::from_slice::<Value>(&body).unwrap()["render_id"].as_str().unwrap().to_string()
            }
        };
        // nobody said how they hang: both as the household's setting says, one picture
        let a = fetch("em32dx_aaaaaa", tokens[0].clone()).await;
        assert_eq!(a, fetch("em32dx_bbbbbb", tokens[1].clone()).await);

        let other = if household.starts_with("portrait") { "landscape" } else { "portrait_ccw" };
        crate::api::set_mount(&st, "em32dx_bbbbbb", other).unwrap();
        let b = fetch("em32dx_bbbbbb", tokens[1].clone()).await;
        assert_ne!(a, b);
        assert_eq!(a, fetch("em32dx_aaaaaa", tokens[0].clone()).await);
        // both are the panel's native buffer; what the Now page calls "on the frame" is the first one's
        for key in [&a, &b] {
            let png = image::open(st.paths.renders.join(format!("{key}.png"))).unwrap();
            assert_eq!((png.width(), png.height()), (2560, 1440));
        }
        assert_eq!(st.db.get_kv(crate::api::KV_SHOWN).as_deref(), Some(a.as_str()));
        let sc = Sched::new(&st.db);
        assert_eq!(sc.s.display.mount, household);
        assert_eq!(sc.frame_mounts(), vec![household.clone(), other.to_string()]);
        // the first frame turned: the web app's previews follow it
        crate::api::set_mount(&st, "em32dx_aaaaaa", other).unwrap();
        assert_eq!(Sched::new(&st.db).s.display.mount, other);
        assert_eq!(Sched::new(&st.db).frame_mounts(), vec![other.to_string()]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
