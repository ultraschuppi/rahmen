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
//! Everything about time lives here: the app sleeps until wake_at, measured on server_time.

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rand::Rng;
use rusqlite::params;
use serde_json::{json, Value};
use std::net::SocketAddr;

use crate::db::{now, Device};
use crate::library;
use crate::sched::Sched;
use crate::{AppState, Shared};

const KINDS: [&str; 2] = ["samsung_em32dx", "circuitpython_generic"];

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
    let t = now();
    let _ = st.db.conn().execute(
        "INSERT INTO devices(device_id, mac, name, kind, fw_version, first_seen, last_seen, ip) VALUES(?,?,?,?,?,?,?,?) \
         ON CONFLICT(device_id) DO UPDATE SET mac=excluded.mac, kind=excluded.kind, \
         fw_version=excluded.fw_version, last_seen=excluded.last_seen, ip=excluded.ip, name=COALESCE(devices.name, excluded.name)",
        params![id, s(body, "mac"), s(body, "name"), s(body, "kind"), s(body, "fw_version"), t, t, ip],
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

fn paired(st: &AppState, d: &Device) -> Response {
    Json(json!({
        "registered": true,
        "device_token": token_for(st, d),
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
        return paired(&st, &d);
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
    let _ = st.db.conn().execute("UPDATE devices SET approved=1 WHERE device_id=?", [&d.device_id]);
    let _ = st.db.set_kv("pairing_code", "null");
    let id = &d.device_id;
    st.db.event("info", &trh!("Frame {id} paired by code", "Rahmen {id} mit Code verbunden"), Some(&d.device_id));
    paired(&st, &st.db.device(&d.device_id).unwrap_or(d))
}

fn auth(st: &AppState, id: &str, headers: &HeaderMap, ip: &str) -> Result<Device, Response> {
    let tok = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    match st.db.device(id) {
        Some(d) if d.approved && !tok.is_empty() && d.token.as_deref() == Some(tok) => {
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
    headers: HeaderMap,
) -> Response {
    if let Err(r) = auth(&st, &id, &headers, &addr.ip().to_string()) {
        return r;
    }
    let st2 = st.clone();
    let res = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<String>> {
        let sc = Sched::new(&st2.db);
        if sc.s.display.test_pattern {
            return Ok(Some(sc.ensure_test_pattern(&st2.paths)?));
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
    if st.db.get_kv(crate::api::KV_SHOWN).as_deref() != Some(key.as_str()) {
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
    let wake_at = Sched::new(&st.db).next_wake(t);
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
