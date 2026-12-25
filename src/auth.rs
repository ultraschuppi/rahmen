//! Sign-in for the web app.
//!
//! - On the LAN one household password is enough (set on first start, from the LAN only).
//! - From outside (Tailscale Serve: HTTPS on the tailnet name) only passkeys work. A passkey
//!   is set up with a one-time code that a signed-in phone on the LAN creates.
//! - The panel's own routes (device API, /install, /renders) stay open: it cannot sign in.
//!
//! Passkeys are checked here directly (ES256 and RS256) instead of with webauthn-rs, which
//! needs OpenSSL. Attestation is not asked for: trust comes from the one-time code.

use crate::{db, Shared};
use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;

pub(crate) const COOKIE: &str = "rahmen_session";
/// Chrome caps cookie lifetimes at 400 days.
const SESSION_SECS: i64 = 400 * 86400;
const CODE_SECS: i64 = 10 * 60;
const CHALLENGE_SECS: i64 = 5 * 60;
const KV_PASSWORD: &str = "auth.password";
const KV_REMOTE: &str = "auth.remote_host";

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    via        TEXT NOT NULL,
    passkey_id INTEGER,
    agent      TEXT,
    created_at INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS passkeys (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    cred_id    TEXT NOT NULL UNIQUE,
    public_key BLOB NOT NULL,
    alg        INTEGER NOT NULL,
    sign_count INTEGER NOT NULL DEFAULT 0,
    rp_id      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used  INTEGER
);
"#;

/// Short-lived state: one-time codes, open passkey challenges, failed attempts.
#[derive(Default)]
pub struct Auth(Mutex<Mem>);

#[derive(Default)]
struct Mem {
    /// one-time code -> expiry
    codes: HashMap<String, i64>,
    /// challenge (base64url) -> (expiry, "create" | "get")
    challenges: HashMap<String, (i64, &'static str)>,
    fails: u32,
    blocked_until: i64,
}

// -- where a request comes from -------------------------------------------------------

/// How a request reached the server.
#[derive(Clone, Debug)]
pub struct Origin {
    /// straight from the home network (password allowed)
    pub lan: bool,
    /// came over HTTPS (Tailscale Serve), so passkeys can work
    pub https: bool,
    /// host name without port, as the browser sees it
    pub host: String,
}

/// Tailscale addresses (100.64.0.0/10, fd7a:115c:a1e0::/48).
pub(crate) fn is_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.octets()[0] == 100 && (v.octets()[1] & 0xc0) == 64,
        IpAddr::V6(v) => v.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

pub(crate) fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback() || o[0] == 10 || (o[0] == 172 && (16..32).contains(&o[1])) || (o[0] == 192 && o[1] == 168) || v.is_link_local()
        }
        IpAddr::V6(v) => {
            if let Some(m) = v.to_ipv4_mapped() {
                return private(IpAddr::V4(m));
            }
            let s = v.segments()[0];
            v.is_loopback() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

pub fn origin(addr: SocketAddr, h: &HeaderMap) -> Origin {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    let host_port = get("x-forwarded-host").or_else(|| get("host")).unwrap_or("");
    let host = host_port
        .strip_prefix('[')
        .and_then(|r| r.split(']').next())
        .unwrap_or_else(|| host_port.rsplit_once(':').map(|(a, _)| a).unwrap_or(host_port))
        .to_ascii_lowercase();
    // Tailscale Serve forwards from 127.0.0.1 and always adds these headers.
    let forwarded = ["x-forwarded-for", "forwarded", "x-forwarded-proto", "x-forwarded-host", "tailscale-user-login"]
        .iter()
        .any(|k| h.contains_key(*k));
    let https = get("x-forwarded-proto") == Some("https") || host.ends_with(".ts.net");
    let lan = !forwarded && !host.ends_with(".ts.net") && private(addr.ip());
    Origin { lan, https, host }
}

// -- helpers ---------------------------------------------------------------------------

fn sha_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn err(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

fn cookie_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.to_string())
}

struct Session {
    via: String,
    passkey_id: Option<i64>,
    last_seen: i64,
    hash: String,
}

fn session(st: &Shared, h: &HeaderMap) -> Option<Session> {
    let hash = sha_hex(cookie_token(h)?.as_bytes());
    let c = st.db.conn();
    c.query_row(
        "SELECT via, passkey_id, last_seen, created_at FROM sessions WHERE token_hash=?",
        [&hash],
        |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)?)),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|s| s.3 + SESSION_SECS > db::now())
    .map(|(via, passkey_id, last_seen, _)| Session { via, passkey_id, last_seen, hash })
}

/// A password session counts only on the LAN; a passkey session anywhere.
fn valid(s: &Session, o: &Origin) -> bool {
    s.via == "passkey" || o.lan
}

/// Creates a session and returns the Set-Cookie value.
fn new_session(st: &Shared, o: &Origin, h: &HeaderMap, via: &str, passkey_id: Option<i64>) -> String {
    let token = B64.encode(rand::random::<[u8; 32]>());
    let agent = h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(|a| a.chars().take(200).collect::<String>());
    let t = db::now();
    let _ = st.db.conn().execute(
        "INSERT INTO sessions(token_hash, via, passkey_id, agent, created_at, last_seen) VALUES (?,?,?,?,?,?)",
        params![sha_hex(token.as_bytes()), via, passkey_id, agent, t, t],
    );
    let secure = if o.https { "; Secure" } else { "" };
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_SECS}{secure}")
}

fn with_cookie(cookie: String, body: Value) -> Response {
    ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
}

fn password_hash(st: &Shared) -> Option<String> {
    st.db.get_kv(KV_PASSWORD).filter(|s| !s.is_empty())
}

impl Auth {
    /// Refuses while too many attempts failed recently.
    fn check_blocked(&self) -> Result<(), Response> {
        let m = self.0.lock().unwrap();
        let wait = m.blocked_until - db::now();
        if wait > 0 {
            return Err(err(StatusCode::TOO_MANY_REQUESTS, &tr!("Too many failed attempts. Please try again in {wait} seconds.", "Zu viele Fehlversuche. Bitte in {wait} Sekunden noch einmal.")));
        }
        Ok(())
    }
    fn failed(&self) {
        let mut m = self.0.lock().unwrap();
        m.fails += 1;
        if m.fails >= 5 {
            let secs = (30i64 << (m.fails - 5).min(5)).min(900);
            m.blocked_until = db::now() + secs;
        }
    }
    fn succeeded(&self) {
        let mut m = self.0.lock().unwrap();
        m.fails = 0;
        m.blocked_until = 0;
    }
    fn challenge(&self, kind: &'static str) -> String {
        let c = B64.encode(rand::random::<[u8; 32]>());
        let mut m = self.0.lock().unwrap();
        let t = db::now();
        m.challenges.retain(|_, (exp, _)| *exp > t);
        m.challenges.insert(c.clone(), (t + CHALLENGE_SECS, kind));
        c
    }
    fn take_challenge(&self, c: &str, kind: &str) -> bool {
        let mut m = self.0.lock().unwrap();
        matches!(m.challenges.remove(c), Some((exp, k)) if k == kind && exp > db::now())
    }
    fn code_ok(&self, code: &str) -> bool {
        let m = self.0.lock().unwrap();
        m.codes.get(&normalize_code(code)).is_some_and(|exp| *exp > db::now())
    }
    fn take_code(&self, code: &str) -> bool {
        let mut m = self.0.lock().unwrap();
        matches!(m.codes.remove(&normalize_code(code)), Some(exp) if exp > db::now())
    }
}

fn normalize_code(c: &str) -> String {
    c.chars().filter(|c| c.is_ascii_digit()).collect()
}

// -- middleware ------------------------------------------------------------------------

/// Guards the web app's routes: a valid session, or 401 (the app then shows the sign-in page).
/// The name of the passkey a request is signed in with (handlers read it as an extension, e.g.
/// to note who shared a picture).
#[derive(Clone)]
pub struct Who(pub String);

/// True when the request carries a valid session of a person.
pub fn signed_in(st: &Shared, addr: SocketAddr, h: &HeaderMap) -> bool {
    let o = origin(addr, h);
    session(st, h).is_some_and(|s| valid(&s, &o))
}

/// The secret of an access token, when the request carries one.
fn bearer(h: &HeaderMap) -> Option<&str> {
    let v = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")).map(str::trim)
}

/// What a token reaches: the operations, the tiles and `/mcp`; with scope `all` also the
/// pictures themselves, uploading one, and the battery's course. Never the rest of the web
/// app's API: settings hold calendar links and can make the server use stored passwords, lists
/// carry webcam addresses, and installing the frame app, updating the server or pairing a
/// device are a person's business. What an agent may know or change of those are operations
/// that leave the secrets out (`ops.rs`).
fn token_may(scope: crate::tokens::Scope, method: &axum::http::Method, path: &str) -> bool {
    // an upload key (a phone's share sheet) adds pictures and reaches nothing else
    if scope == crate::tokens::Scope::Upload {
        return method == axum::http::Method::POST && path == "/api/photos";
    }
    if path == "/api/op" || path.starts_with("/api/op/") || path == "/api/tiles" || path.starts_with("/api/tiles/") || path == "/mcp" {
        return true;
    }
    if scope != crate::tokens::Scope::All {
        return false;
    }
    if method == axum::http::Method::POST {
        return path == "/api/photos";
    }
    if method != axum::http::Method::GET {
        return false;
    }
    const READ: [&str; 1] = ["/api/battery"];
    let picture = path.strip_prefix("/photos/").and_then(|r| r.split_once('/')).is_some_and(|(id, what)| id.parse::<i64>().is_ok() && ["thumb", "image", "preview"].contains(&what));
    READ.contains(&path) || picture || path.strip_prefix("/previews/").is_some_and(|n| !n.contains('/'))
}

/// A request with an access token (`tokens.rs`), from home or from outside: scripts and agents
/// often run elsewhere.
async fn with_token(st: &Shared, addr: SocketAddr, secret: &str, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let Some(t) = crate::tokens::check(&st.db, secret) else {
        let mut r = err(StatusCode::UNAUTHORIZED, "this token is unknown, revoked or expired");
        if path == "/mcp" {
            if let Ok(v) = format!("{}, error=\"invalid_token\"", crate::oauth::challenge(addr, req.headers())).parse() {
                r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
            }
        }
        return r;
    };
    if !crate::tokens::within_rate(t.id) {
        return err(StatusCode::TOO_MANY_REQUESTS, "too many calls with this token in this hour");
    }
    if !token_may(t.scope, req.method(), &path) {
        return err(StatusCode::FORBIDDEN, "tokens reach the operations (/api/op), the tiles and /mcp; this is done signed in to the web app");
    }
    if t.scope == crate::tokens::Scope::Upload {
        // a key on a phone: one picture per request, so many a day, never a huge body
        let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
        if declared.is_some_and(|n| n > crate::tokens::UPLOAD_BODY) {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "one picture of at most 30 MB per request");
        }
        if !crate::tokens::within_uploads(t.id) {
            return err(StatusCode::TOO_MANY_REQUESTS, "this key has sent its pictures for today");
        }
        req = req.map(|b| axum::body::Body::new(http_body_util::Limited::new(b, crate::tokens::UPLOAD_BODY)));
    }
    req.extensions_mut().insert(crate::tokens::Actor::Token(t));
    next.run(req).await
}

pub async fn require(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, mut req: Request, next: Next) -> Response {
    if let Some(secret) = bearer(req.headers()).map(str::to_string) {
        return with_token(&st, addr, &secret, req, next).await;
    }
    if req.uri().path() == "/mcp" {
        // applications sign in with OAuth: tell them where to start
        let mut r = err(StatusCode::UNAUTHORIZED, "sign in with OAuth or send an access token");
        if let Ok(v) = crate::oauth::challenge(addr, req.headers()).parse() {
            r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
        }
        return r;
    }
    req.extensions_mut().insert(crate::tokens::Actor::Person);
    let o = origin(addr, req.headers());
    match session(&st, req.headers()) {
        Some(s) if valid(&s, &o) => {
            if db::now() - s.last_seen > 300 {
                let _ = st.db.conn().execute("UPDATE sessions SET last_seen=? WHERE token_hash=?", params![db::now(), s.hash]);
            }
            if let Some(id) = s.passkey_id {
                let name = st.db.conn().query_row("SELECT name FROM passkeys WHERE id=?", [id], |r| r.get::<_, String>(0)).ok();
                if let Some(n) = name {
                    req.extensions_mut().insert(Who(n));
                }
            }
            next.run(req).await
        }
        _ if req.uri().path() == "/share" => Redirect::to("/#/anmelden?geteilt=1").into_response(),
        _ => err(StatusCode::UNAUTHORIZED, &tr!("Please sign in.", "Bitte anmelden.")),
    }
}

/// The panel's own routes (device API, /install, /renders): open without sign-in, but only on
/// the LAN. The panel hangs at home; from outside nobody needs them, and the renders show
/// family photos and calendar entries.
pub async fn lan_only(ConnectInfo(addr): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    if origin(addr, req.headers()).lan {
        next.run(req).await
    } else {
        err(StatusCode::FORBIDDEN, &tr!("Only on the home Wi-Fi.", "Nur im WLAN zu Hause."))
    }
}

// -- public endpoints ------------------------------------------------------------------

/// What the sign-in page needs to know.
pub async fn status(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    let o = origin(addr, &h);
    if !o.lan && o.host.ends_with(".ts.net") && st.db.get_kv(KV_REMOTE).as_deref() != Some(&o.host) {
        let _ = st.db.set_kv(KV_REMOTE, &o.host);
    }
    let s = session(&st, &h).filter(|s| valid(s, &o));
    let name = s.as_ref().and_then(|s| s.passkey_id).and_then(|id| {
        st.db.conn().query_row("SELECT name FROM passkeys WHERE id=?", [id], |r| r.get::<_, String>(0)).ok()
    });
    Json(json!({
        "lan": o.lan,
        "https": o.https,
        "setup": password_hash(&st).is_none(),
        "signed_in": s.is_some(),
        "via": s.as_ref().map(|s| s.via.clone()),
        "passkey": name,
        // a tailnet peer that found us by MagicDNS name: show it the LAN address instead
        "lan_url": (!o.lan && is_tailnet(addr.ip())).then(|| crate::api::server_url(st.port)).flatten(),
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct PasswordBody {
    password: String,
}

/// First start: sets the household password (from the LAN only, and only once).
pub async fn setup(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<PasswordBody>) -> Response {
    let o = origin(addr, &h);
    if !o.lan {
        return err(StatusCode::FORBIDDEN, &tr!("The password can only be set on the home Wi-Fi.", "Das Passwort lässt sich nur im WLAN zu Hause festlegen."));
    }
    if password_hash(&st).is_some() {
        return err(StatusCode::CONFLICT, &tr!("There already is a password.", "Es gibt schon ein Passwort."));
    }
    if let Err(e) = set_password(&st, &b.password) {
        return e;
    }
    st.db.event("info", &trh!("Password for the web app set", "Passwort für die Web-App festgelegt"), None);
    with_cookie(new_session(&st, &o, &h, "password", None), json!({ "ok": true }))
}

fn set_password(st: &Shared, pw: &str) -> Result<(), Response> {
    store_password(&st.db, pw).map_err(|e| err(StatusCode::BAD_REQUEST, &e))
}

/// Hashes and stores the household password. Also used by `rahmen set-password` on the server.
pub fn store_password(db: &db::Db, pw: &str) -> Result<(), String> {
    if pw.chars().count() < 8 {
        return Err(tr!("The password needs at least 8 characters.", "Das Passwort braucht mindestens 8 Zeichen."));
    }
    let hash = Argon2::default()
        .hash_password(pw.as_bytes(), &SaltString::generate(&mut OsRng))
        .map_err(|e| e.to_string())?
        .to_string();
    db.set_kv(KV_PASSWORD, &hash).map_err(|e| e.to_string())
}

/// `rahmen set-password`: sets a new password from a terminal on the server (forgotten, or
/// to be sure nobody else still knows it). Ends every password sign-in; passkeys stay.
pub fn set_password_cli(db: &db::Db) -> anyhow::Result<()> {
    let first = rpassword::prompt_password(trh!("New password for the web app (at least 8 characters): ", "Neues Passwort für die Web-App (mindestens 8 Zeichen): "))?;
    let second = rpassword::prompt_password(trh!("Once more: ", "Noch einmal: "))?;
    if first != second {
        anyhow::bail!(trh!("The two entries differ, nothing changed.", "Die beiden Eingaben sind verschieden, nichts geändert."));
    }
    store_password(db, &first).map_err(anyhow::Error::msg)?;
    let n = db.conn().execute("DELETE FROM sessions WHERE via='password'", [])?;
    db.event("info", &trh!("Web app password reset on the server, {n} sign-ins ended", "Passwort der Web-App am Server neu gesetzt, {n} Anmeldungen beendet"), None);
    println!("{}", trh!("Password set. {n} devices must sign in again on the home Wi-Fi; passkeys stay.", "Passwort gesetzt. {n} Geräte müssen sich im WLAN neu anmelden; Passkeys bleiben."));
    Ok(())
}

fn password_ok(st: &Shared, pw: &str) -> bool {
    password_hash(st)
        .and_then(|h| PasswordHash::new(&h).ok().map(|p| Argon2::default().verify_password(pw.as_bytes(), &p).is_ok()))
        .unwrap_or(false)
}

pub async fn login(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<PasswordBody>) -> Response {
    let o = origin(addr, &h);
    if !o.lan {
        return err(StatusCode::FORBIDDEN, &tr!("Away from home, signing in only works with a passkey.", "Von unterwegs geht die Anmeldung nur mit Passkey."));
    }
    if let Err(r) = st.auth.check_blocked() {
        return r;
    }
    let st2 = st.clone();
    let ok = tokio::task::spawn_blocking(move || password_ok(&st2, &b.password)).await.unwrap_or(false);
    if !ok {
        st.auth.failed();
        let ip = addr.ip();
        st.db.event("warn", &trh!("Wrong password for the web app (from {ip})", "Falsches Passwort für die Web-App (von {ip})"), None);
        return err(StatusCode::UNAUTHORIZED, &tr!("The password is not right.", "Das Passwort stimmt nicht."));
    }
    st.auth.succeeded();
    with_cookie(new_session(&st, &o, &h, "password", None), json!({ "ok": true }))
}

pub async fn logout(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    if let Some(s) = session(&st, &h) {
        let _ = st.db.conn().execute("DELETE FROM sessions WHERE token_hash=?", [s.hash]);
    }
    let secure = if origin(addr, &h).https { "; Secure" } else { "" };
    with_cookie(format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}"), json!({ "ok": true }))
}

// -- passkeys --------------------------------------------------------------------------

fn need_https(o: &Origin) -> Result<(), Response> {
    if o.https {
        Ok(())
    } else {
        Err(err(StatusCode::BAD_REQUEST, &tr!("Passkeys only work over the HTTPS address (Tailscale).", "Passkeys gehen nur über die HTTPS-Adresse (Tailscale).")))
    }
}

#[derive(Deserialize)]
pub struct RegisterStart {
    code: String,
    name: String,
}

/// Options for navigator.credentials.create(), once the one-time code checks out.
pub async fn register_options(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<RegisterStart>) -> Response {
    let o = origin(addr, &h);
    if let Err(r) = need_https(&o).and_then(|_| st.auth.check_blocked()) {
        return r;
    }
    if !st.auth.code_ok(&b.code) {
        st.auth.failed();
        return err(
            StatusCode::FORBIDDEN,
            &tr!(
                "The code is wrong or has expired. Get a new one on the home Wi-Fi under Settings › Access.",
                "Der Code stimmt nicht oder ist abgelaufen. Im WLAN unter Einstellungen › Zugang einen neuen holen."
            ),
        );
    }
    let name = b.name.trim().to_string();
    let name = if name.is_empty() { tr!("Phone", "Handy") } else { name };
    let exclude: Vec<Value> = {
        let c = st.db.conn();
        let mut q = c.prepare("SELECT cred_id FROM passkeys WHERE rp_id=?").unwrap();
        q.query_map([&o.host], |r| r.get::<_, String>(0))
            .map(|it| it.flatten().map(|id| json!({ "type": "public-key", "id": id })).collect())
            .unwrap_or_default()
    };
    Json(json!({
        "challenge": st.auth.challenge("create"),
        "rp": { "id": o.host, "name": tr!("Picture frame", "Bilderrahmen") },
        "user": { "id": B64.encode(rand::random::<[u8; 16]>()), "name": name, "displayName": name },
        "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }, { "type": "public-key", "alg": -257 }],
        "authenticatorSelection": { "residentKey": "required", "userVerification": "required" },
        "attestation": "none",
        "timeout": 120000,
        "excludeCredentials": exclude,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct RegisterFinish {
    code: String,
    name: String,
    id: String,
    client_data: String,
    auth_data: String,
    public_key: String,
    alg: i64,
}

/// Checks clientDataJSON and authenticatorData against this request; returns the decoded authData.
fn check_ceremony(st: &Shared, o: &Origin, client_data: &str, auth_data: &str, kind: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let cd_raw = B64.decode(client_data).map_err(|_| "clientData".to_string())?;
    let cd: Value = serde_json::from_slice(&cd_raw).map_err(|_| "clientData".to_string())?;
    if cd["type"] != format!("webauthn.{kind}") {
        return Err(tr!("type", "Typ"));
    }
    if cd["origin"] != format!("https://{}", o.host) {
        return Err(tr!("origin", "Herkunft"));
    }
    if !st.auth.take_challenge(cd["challenge"].as_str().unwrap_or(""), kind) {
        return Err(tr!("challenge expired", "Challenge abgelaufen"));
    }
    let ad = B64.decode(auth_data).map_err(|_| "authData".to_string())?;
    if ad.len() < 37 || ad[..32] != Sha256::digest(o.host.as_bytes())[..] {
        return Err("rpId".into());
    }
    // user present and user verified
    if ad[32] & 0x05 != 0x05 {
        return Err(tr!("not confirmed", "nicht bestätigt"));
    }
    Ok((ad, cd_raw))
}

fn verify_sig(alg: i64, spki: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    match alg {
        -7 => {
            use p256::ecdsa::signature::Verifier;
            use p256::pkcs8::DecodePublicKey;
            let (Ok(k), Ok(s)) = (p256::ecdsa::VerifyingKey::from_public_key_der(spki), p256::ecdsa::Signature::from_der(sig)) else {
                return false;
            };
            k.verify(msg, &s).is_ok()
        }
        -257 => {
            use rsa::pkcs8::DecodePublicKey;
            use rsa::signature::Verifier;
            let (Ok(k), Ok(s)) = (rsa::PublicKey::from_public_key_der(spki), rsa::pkcs1v15::Signature::try_from(sig)) else {
                return false;
            };
            rsa::pkcs1v15::VerifyingKey::<rsa::sha2::Sha256>::new(k).verify(msg, &s).is_ok()
        }
        _ => false,
    }
}

fn key_parses(alg: i64, spki: &[u8]) -> bool {
    match alg {
        -7 => {
            use p256::pkcs8::DecodePublicKey;
            p256::ecdsa::VerifyingKey::from_public_key_der(spki).is_ok()
        }
        -257 => {
            use rsa::pkcs8::DecodePublicKey;
            rsa::PublicKey::from_public_key_der(spki).is_ok()
        }
        _ => false,
    }
}

pub async fn register(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<RegisterFinish>) -> Response {
    let o = origin(addr, &h);
    if let Err(r) = need_https(&o) {
        return r;
    }
    let ad = match check_ceremony(&st, &o, &b.client_data, &b.auth_data, "create") {
        Ok((ad, _)) => ad,
        Err(e) => return err(StatusCode::BAD_REQUEST, &tr!("Passkey not accepted ({e}).", "Passkey nicht angenommen ({e}).")),
    };
    let spki = B64.decode(&b.public_key).unwrap_or_default();
    if !key_parses(b.alg, &spki) {
        return err(StatusCode::BAD_REQUEST, &tr!("This device offers a method the server does not know.", "Dieses Gerät bietet ein Verfahren an, das der Server nicht kennt."));
    }
    if !st.auth.take_code(&b.code) {
        return err(StatusCode::FORBIDDEN, &tr!("The code has expired in the meantime. Please get a new one.", "Der Code ist inzwischen abgelaufen. Bitte einen neuen holen."));
    }
    let count = if ad.len() >= 37 { u32::from_be_bytes([ad[33], ad[34], ad[35], ad[36]]) } else { 0 };
    let name = b.name.trim().chars().take(60).collect::<String>();
    let name = if name.is_empty() { tr!("Phone", "Handy") } else { name };
    let id = {
        let c = st.db.conn();
        if let Err(e) = c.execute(
            "INSERT INTO passkeys(name, cred_id, public_key, alg, sign_count, rp_id, created_at, last_used) VALUES (?,?,?,?,?,?,?,?)",
            params![name, b.id, spki, b.alg, count, o.host, db::now(), db::now()],
        ) {
            return err(StatusCode::BAD_REQUEST, &tr!("Passkey not saved: {e}", "Passkey nicht gespeichert: {e}"));
        }
        c.last_insert_rowid()
    };
    st.db.event("info", &trh!("Passkey “{name}” set up", "Passkey „{name}“ eingerichtet"), None);
    with_cookie(new_session(&st, &o, &h, "passkey", Some(id)), json!({ "ok": true }))
}

pub async fn login_options(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    let o = origin(addr, &h);
    if let Err(r) = need_https(&o) {
        return r;
    }
    Json(json!({ "challenge": st.auth.challenge("get"), "rpId": o.host, "userVerification": "required", "timeout": 120000 })).into_response()
}

#[derive(Deserialize)]
pub struct LoginFinish {
    id: String,
    client_data: String,
    auth_data: String,
    signature: String,
}

pub async fn passkey_login(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<LoginFinish>) -> Response {
    let o = origin(addr, &h);
    if let Err(r) = need_https(&o).and_then(|_| st.auth.check_blocked()) {
        return r;
    }
    let key = st
        .db
        .conn()
        .query_row(
            "SELECT id, name, public_key, alg, sign_count FROM passkeys WHERE cred_id=? AND rp_id=?",
            params![b.id, o.host],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((id, name, spki, alg, stored)) = key else {
        st.auth.failed();
        return err(StatusCode::UNAUTHORIZED, &tr!("The frame does not know this passkey (any more). Set it up again on the home Wi-Fi.", "Diesen Passkey kennt der Rahmen nicht (mehr). Im WLAN neu einrichten."));
    };
    let (ad, cd_raw) = match check_ceremony(&st, &o, &b.client_data, &b.auth_data, "get") {
        Ok(x) => x,
        Err(e) => {
            st.auth.failed();
            return err(StatusCode::UNAUTHORIZED, &tr!("Sign-in not accepted ({e}).", "Anmeldung nicht angenommen ({e})."));
        }
    };
    let mut msg = ad.clone();
    msg.extend_from_slice(&Sha256::digest(&cd_raw));
    if !verify_sig(alg, &spki, &msg, &B64.decode(&b.signature).unwrap_or_default()) {
        st.auth.failed();
        st.db.event("warn", &trh!("Passkey “{name}”: invalid signature", "Passkey „{name}“: Signatur ungültig"), None);
        return err(StatusCode::UNAUTHORIZED, &tr!("Sign-in not accepted (signature).", "Anmeldung nicht angenommen (Signatur)."));
    }
    let count = u32::from_be_bytes([ad[33], ad[34], ad[35], ad[36]]) as i64;
    if count != 0 && stored != 0 && count <= stored {
        st.db.event("warn", &trh!("Passkey “{name}”: counter went back, possibly a copy", "Passkey „{name}“: Zähler ging zurück, mögliche Kopie"), None);
        return err(StatusCode::UNAUTHORIZED, &tr!("Sign-in not accepted (counter).", "Anmeldung nicht angenommen (Zähler)."));
    }
    st.auth.succeeded();
    let _ = st.db.conn().execute("UPDATE passkeys SET sign_count=?, last_used=? WHERE id=?", params![count, db::now(), id]);
    with_cookie(new_session(&st, &o, &h, "passkey", Some(id)), json!({ "ok": true }))
}

// -- managing access (signed in) -------------------------------------------------------

/// The tailnet name of this machine: learnt from the first request over Tailscale, else
/// asked from the tailscale command line tool.
fn remote_host(st: &Shared) -> Option<String> {
    // Tailscale's own answer first: the saved name may belong to the machine the data came
    // from (moved from a PC to a Pi). The saved one only when Tailscale can't be asked.
    if let crate::tailscale::Asked::Json(v) = crate::tailscale::ask(&["status", "--json"]) {
        // installed but switched off: its address would lead nowhere
        if v["BackendState"] != "Running" {
            return None;
        }
        if let Some(name) = v["Self"]["DNSName"].as_str().map(|s| s.trim_end_matches('.').to_string()).filter(|s| !s.is_empty()) {
            if st.db.get_kv(KV_REMOTE).as_deref() != Some(name.as_str()) {
                let _ = st.db.set_kv(KV_REMOTE, &name);
            }
            return Some(name);
        }
    }
    st.db.get_kv(KV_REMOTE).filter(|h| !h.is_empty())
}

/// One-time code for setting up a passkey; only from the LAN.
pub async fn new_code(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    if !origin(addr, &h).lan {
        return err(StatusCode::FORBIDDEN, &tr!("New passkeys can only be set up on the home Wi-Fi.", "Neue Passkeys lassen sich nur im WLAN zu Hause einrichten."));
    }
    let code = format!("{:08}", rand::random::<u32>() % 100_000_000);
    {
        let mut m = st.auth.0.lock().unwrap();
        let t = db::now();
        m.codes.retain(|_, exp| *exp > t);
        m.codes.insert(code.clone(), t + CODE_SECS);
    }
    let st2 = st.clone();
    let host = tokio::task::spawn_blocking(move || remote_host(&st2)).await.ok().flatten();
    let url = host.map(|h| format!("https://{h}/#/anmelden?code={code}"));
    let qr = url.as_ref().and_then(|u| {
        qrcode::QrCode::new(u.as_bytes())
            .ok()
            .map(|q| q.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build())
    });
    Json(json!({ "code": format!("{} {}", &code[..4], &code[4..]), "minutes": CODE_SECS / 60, "url": url, "qr": qr })).into_response()
}

pub async fn access(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    let o = origin(addr, &h);
    let mine = session(&st, &h).and_then(|s| s.passkey_id);
    let remote = st.db.get_kv(KV_REMOTE);
    let c = st.db.conn();
    let mut q = c.prepare("SELECT id, name, rp_id, created_at, last_used FROM passkeys ORDER BY created_at").unwrap();
    let keys: Vec<Value> = q
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(json!({ "id": id, "name": r.get::<_, String>(1)?, "host": r.get::<_, String>(2)?,
                       "created_at": r.get::<_, i64>(3)?, "last_used": r.get::<_, Option<i64>>(4)?, "this": mine == Some(id) }))
        })
        .map(|it| it.flatten().collect())
        .unwrap_or_default();
    let sessions: i64 = c.query_row("SELECT COUNT(*) FROM sessions WHERE via='password'", [], |r| r.get(0)).unwrap_or(0);
    Json(json!({ "lan": o.lan, "passkeys": keys, "password_sessions": sessions, "remote_host": remote })).into_response()
}

#[derive(Deserialize)]
pub struct OutsideQuery {
    check: Option<String>,
}

/// How far the way from outside is built (Tailscale on this machine, read only), for the
/// checklist under Settings › Access. With `?check` the address is opened as well.
pub async fn outside(State(st): State<Shared>, axum::extract::Query(q): axum::extract::Query<OutsideQuery>) -> Response {
    let check = q.check.is_some();
    let out = tokio::task::spawn_blocking(move || {
        let o = crate::tailscale::look(st.port);
        let reached = o.url.as_deref().filter(|_| check).map(|u| match crate::tailscale::reaches(u) {
            Ok(()) => json!({ "ok": true }),
            Err(e) => json!({ "ok": false, "error": e }),
        });
        json!({
            "step": o.step.key(), "host": o.host, "url": o.url, "unsure": o.unsure, "reached": reached,
            // a name a request once came in under, when Tailscale itself cannot be asked
            "seen": st.db.get_kv(KV_REMOTE).filter(|h| !h.is_empty()),
            "os": std::env::consts::OS, "port": st.port,
        })
    })
    .await
    .unwrap_or(Value::Null);
    Json(out).into_response()
}

pub async fn passkey_delete(State(st): State<Shared>, Path(id): Path<i64>) -> Response {
    let c = st.db.conn();
    let name: Option<String> = c.query_row("SELECT name FROM passkeys WHERE id=?", [id], |r| r.get(0)).optional().ok().flatten();
    let _ = c.execute("DELETE FROM sessions WHERE passkey_id=?", [id]);
    let _ = c.execute("DELETE FROM passkeys WHERE id=?", [id]);
    drop(c);
    if let Some(n) = name {
        st.db.event("info", &trh!("Passkey “{n}” removed", "Passkey „{n}“ entfernt"), None);
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
pub struct ChangePassword {
    old: String,
    new: String,
}

/// Changes the password from the LAN; signs out every other password session.
pub async fn change_password(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<ChangePassword>) -> Response {
    if !origin(addr, &h).lan {
        return err(StatusCode::FORBIDDEN, &tr!("The password can only be changed on the home Wi-Fi.", "Das Passwort lässt sich nur im WLAN zu Hause ändern."));
    }
    if let Err(r) = st.auth.check_blocked() {
        return r;
    }
    let st2 = st.clone();
    let old = b.old.clone();
    if !tokio::task::spawn_blocking(move || password_ok(&st2, &old)).await.unwrap_or(false) {
        st.auth.failed();
        return err(StatusCode::UNAUTHORIZED, &tr!("The current password is not right.", "Das bisherige Passwort stimmt nicht."));
    }
    if let Err(e) = set_password(&st, &b.new) {
        return e;
    }
    let me = session(&st, &h).map(|s| s.hash).unwrap_or_default();
    let n = st.db.conn().execute("DELETE FROM sessions WHERE via='password' AND token_hash<>?", [me]).unwrap_or(0);
    st.db.event("info", &trh!("Web app password changed, {n} other sign-ins ended", "Passwort der Web-App geändert, {n} andere Anmeldungen beendet"), None);
    Json(json!({ "ok": true, "signed_out": n })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn hm(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn lan_or_not() {
        let lan: SocketAddr = "192.168.1.50:5000".parse().unwrap();
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let tailnet: SocketAddr = "100.101.1.2:5000".parse().unwrap();
        let o = origin(lan, &hm(&[("host", "192.168.1.10:8765")]));
        assert!(o.lan && !o.https && o.host == "192.168.1.10");
        // Tailscale Serve: from loopback, with forwarding headers and the ts.net name
        let o = origin(local, &hm(&[("host", "pc.tail1.ts.net"), ("x-forwarded-for", "100.1.2.3"), ("x-forwarded-proto", "https")]));
        assert!(!o.lan && o.https && o.host == "pc.tail1.ts.net");
        // the ts.net name alone is enough to count as remote
        assert!(!origin(local, &hm(&[("host", "pc.tail1.ts.net")])).lan);
        // plain http to the tailnet address: neither LAN nor HTTPS
        let o = origin(tailnet, &hm(&[("host", "100.101.1.2:8765")]));
        assert!(!o.lan && !o.https);
        assert!(origin(local, &hm(&[("host", "localhost:8765")])).lan);
        assert!(!origin("8.8.8.8:1".parse().unwrap(), &hm(&[])).lan);
    }

    #[test]
    fn es256_signature() {
        use p256::ecdsa::{signature::Signer, SigningKey};
        use p256::pkcs8::EncodePublicKey;
        let sk = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let spki = sk.verifying_key().to_public_key_der().unwrap();
        let sig: p256::ecdsa::Signature = sk.sign(b"hello");
        assert!(key_parses(-7, spki.as_bytes()));
        assert!(verify_sig(-7, spki.as_bytes(), b"hello", sig.to_der().as_bytes()));
        assert!(!verify_sig(-7, spki.as_bytes(), b"hellO", sig.to_der().as_bytes()));
    }

    /// RS256 passkeys: reachable from outside, so the refusals matter as much as the yes.
    #[test]
    fn rs256_signature() {
        use rsa::pkcs8::{DecodePrivateKey, EncodePublicKey};
        use rsa::signature::{SignatureEncoding, Signer};
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        let der = B64.decode(include_str!("testdata/package-test.key.b64").trim()).unwrap();
        let key = rsa::PrivateKey::from_pkcs8_der(&der).unwrap();
        let spki = key.to_public_key().to_public_key_der().unwrap();
        let sig = rsa::pkcs1v15::SigningKey::<rsa::sha2::Sha256>::new(key).sign(b"hello").to_vec();
        assert!(key_parses(-257, spki.as_bytes()));
        assert!(verify_sig(-257, spki.as_bytes(), b"hello", &sig));
        assert!(!verify_sig(-257, spki.as_bytes(), b"hellO", &sig), "another message");
        let mut flipped = sig.clone();
        flipped[100] ^= 1;
        assert!(!verify_sig(-257, spki.as_bytes(), b"hello", &flipped), "a flipped bit");
        assert!(!verify_sig(-257, spki.as_bytes(), b"hello", &sig[..sig.len() - 1]), "too short");
        assert!(!verify_sig(-257, spki.as_bytes(), b"hello", &[]), "empty");
        assert!(!verify_sig(-257, b"junk", b"hello", &sig), "no key");
    }

    #[test]
    fn codes() {
        assert_eq!(normalize_code("1234 5678"), "12345678");
        let a = Auth::default();
        a.0.lock().unwrap().codes.insert("12345678".into(), db::now() + 60);
        assert!(a.code_ok("1234-5678"));
        assert!(a.take_code("1234 5678"));
        assert!(!a.take_code("12345678"));
    }
}

/// The whole flow over HTTP, with a simulated passkey (a P-256 key held by the test).
#[cfg(test)]
mod flow {
    use super::*;
    use crate::{app, library, AppState};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use p256::ecdsa::{signature::Signer, SigningKey};
    use p256::pkcs8::EncodePublicKey;
    use std::sync::Arc;
    use tower::ServiceExt;

    const HOST: &str = "pc.tail1.ts.net";

    struct T {
        st: Shared,
    }

    impl T {
        fn new() -> T {
            let dir = std::env::temp_dir().join(format!("rahmen-auth-{}", rand::random::<u64>()));
            let paths = library::Paths::new(&dir).unwrap();
            let db = db::Db::open(&dir.join("rahmen.db")).unwrap();
            T { st: Arc::new(AppState { db, paths, port: 8765, auth: Auth::default() }) }
        }
        /// (status, set-cookie token, json body)
        async fn call(&self, remote: bool, method: &str, path: &str, cookie: Option<&str>, body: Value) -> (u16, Option<String>, Value) {
            let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
            if remote {
                r = r.header("host", HOST).header("x-forwarded-for", "100.64.0.9").header("x-forwarded-proto", "https");
            } else {
                r = r.header("host", "192.168.1.10:8765");
            }
            if let Some(c) = cookie {
                r = r.header("cookie", format!("{COOKIE}={c}"));
            }
            let mut req = r.body(Body::from(if body.is_null() { String::new() } else { body.to_string() })).unwrap();
            let addr: SocketAddr = if remote { "127.0.0.1:40000" } else { "192.168.1.50:40000" }.parse().unwrap();
            req.extensions_mut().insert(ConnectInfo(addr));
            let resp = app(self.st.clone()).oneshot(req).await.unwrap();
            let status = resp.status().as_u16();
            let token = resp
                .headers()
                .get("set-cookie")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(';').next())
                .and_then(|v| v.split_once('='))
                .map(|(_, t)| t.to_string())
                .filter(|t| !t.is_empty());
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (status, token, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }
    }

    fn client_data(kind: &str, challenge: &str, origin: &str) -> Vec<u8> {
        json!({ "type": format!("webauthn.{kind}"), "challenge": challenge, "origin": origin, "crossOrigin": false }).to_string().into_bytes()
    }
    fn auth_data(count: u32) -> Vec<u8> {
        let mut ad = Sha256::digest(HOST.as_bytes()).to_vec();
        ad.push(0x05);
        ad.extend_from_slice(&count.to_be_bytes());
        ad
    }

    #[tokio::test]
    async fn password_then_passkey() {
        let t = T::new();
        // nothing works before signing in; the panel's routes are not affected
        assert_eq!(t.call(false, "GET", "/api/auth/access", None, Value::Null).await.0, 401);
        let (_, _, s) = t.call(false, "GET", "/api/auth", None, Value::Null).await;
        assert_eq!((s["lan"].as_bool(), s["setup"].as_bool()), (Some(true), Some(true)));
        // the password can't be set from outside, and needs 8 characters
        assert_eq!(t.call(true, "POST", "/api/auth/setup", None, json!({ "password": "geheim123" })).await.0, 403);
        assert_eq!(t.call(false, "POST", "/api/auth/setup", None, json!({ "password": "kurz" })).await.0, 400);
        let (code, lan, _) = t.call(false, "POST", "/api/auth/setup", None, json!({ "password": "geheim123" })).await;
        assert_eq!(code, 200);
        let lan = lan.unwrap();
        assert_eq!(t.call(false, "POST", "/api/auth/setup", None, json!({ "password": "anderes123" })).await.0, 409);
        assert_eq!(t.call(false, "GET", "/api/auth/access", Some(&lan), Value::Null).await.0, 200);
        assert_eq!(t.call(false, "GET", "/api/auth/outside", None, Value::Null).await.0, 401);
        let (code, _, o) = t.call(false, "GET", "/api/auth/outside", Some(&lan), Value::Null).await;
        assert!(code == 200 && o["step"].is_string() && o["port"] == 8765, "{o}");
        // wrong password, then the right one
        assert_eq!(t.call(false, "POST", "/api/auth/login", None, json!({ "password": "falsch" })).await.0, 401);
        assert_eq!(t.call(false, "POST", "/api/auth/login", None, json!({ "password": "geheim123" })).await.0, 200);
        // from outside: no password sign-in, and a password session does not count
        assert_eq!(t.call(true, "POST", "/api/auth/login", None, json!({ "password": "geheim123" })).await.0, 403);
        assert_eq!(t.call(true, "GET", "/api/auth/access", Some(&lan), Value::Null).await.0, 401);
        // codes only at home
        assert_eq!(t.call(true, "POST", "/api/auth/code", Some(&lan), Value::Null).await.0, 401);
        let (_, _, c) = t.call(false, "POST", "/api/auth/code", Some(&lan), Value::Null).await;
        let code = c["code"].as_str().unwrap().to_string();
        // a wrong code gets no options
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/register-options", None, json!({ "code": "0000 0000", "name": "x" })).await.0, 403);
        let (st, _, o) = t.call(true, "POST", "/api/auth/passkey/register-options", None, json!({ "code": code, "name": "Pixel" })).await;
        assert_eq!(st, 200);
        assert_eq!(o["rp"]["id"], HOST);
        // the phone creates its key
        let sk = SigningKey::from_slice(&[9u8; 32]).unwrap();
        let spki = sk.verifying_key().to_public_key_der().unwrap();
        let cred_id = B64.encode(b"credential-1");
        let origin = format!("https://{HOST}");
        let reg = |challenge: &str| {
            json!({ "code": code, "name": "Pixel", "id": cred_id, "alg": -7,
                    "client_data": B64.encode(client_data("create", challenge, &origin)),
                    "auth_data": B64.encode(auth_data(0)), "public_key": B64.encode(spki.as_bytes()) })
        };
        // a made-up challenge is refused
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/register", None, reg("ZmFrZQ")).await.0, 400);
        let (st, phone, _) = t.call(true, "POST", "/api/auth/passkey/register", None, reg(o["challenge"].as_str().unwrap())).await;
        assert_eq!(st, 200);
        let phone = phone.unwrap();
        assert_eq!(t.call(true, "GET", "/api/auth/access", Some(&phone), Value::Null).await.0, 200);
        // the code is used up
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/register-options", None, json!({ "code": code, "name": "x" })).await.0, 403);
        // signing in later with the passkey
        let sign_in = |challenge: &str, count: u32, key: &SigningKey, origin: &str| {
            let cd = client_data("get", challenge, origin);
            let ad = auth_data(count);
            let mut msg = ad.clone();
            msg.extend_from_slice(&Sha256::digest(&cd));
            let sig: p256::ecdsa::Signature = key.sign(&msg);
            json!({ "id": cred_id, "client_data": B64.encode(cd), "auth_data": B64.encode(ad), "signature": B64.encode(sig.to_der().as_bytes()) })
        };
        let ch = |v: Value| v["challenge"].as_str().unwrap().to_string();
        let (_, _, o) = t.call(true, "POST", "/api/auth/passkey/login-options", None, Value::Null).await;
        let body = sign_in(&ch(o), 1, &sk, &origin);
        let (st, again, _) = t.call(true, "POST", "/api/auth/passkey/login", None, body.clone()).await;
        assert_eq!(st, 200);
        assert!(again.is_some());
        // the same answer twice: challenge used up
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/login", None, body).await.0, 401);
        // another key, another site, a counter going back: all refused
        let (_, _, o) = t.call(true, "POST", "/api/auth/passkey/login-options", None, Value::Null).await;
        let other = SigningKey::from_slice(&[3u8; 32]).unwrap();
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/login", None, sign_in(&ch(o), 2, &other, &origin)).await.0, 401);
        let (_, _, o) = t.call(true, "POST", "/api/auth/passkey/login-options", None, Value::Null).await;
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/login", None, sign_in(&ch(o), 2, &sk, "https://evil.example")).await.0, 401);
        let (_, _, o) = t.call(true, "POST", "/api/auth/passkey/login-options", None, Value::Null).await;
        assert_eq!(t.call(true, "POST", "/api/auth/passkey/login", None, sign_in(&ch(o), 1, &sk, &origin)).await.0, 401);
        // removing the passkey ends its sessions
        let (_, _, z) = t.call(false, "GET", "/api/auth/access", Some(&lan), Value::Null).await;
        let id = z["passkeys"][0]["id"].as_i64().unwrap();
        assert_eq!(t.call(false, "DELETE", &format!("/api/auth/passkeys/{id}"), Some(&lan), Value::Null).await.0, 200);
        assert_eq!(t.call(true, "GET", "/api/auth/access", Some(&phone), Value::Null).await.0, 401);
        // the panel's routes stay open
        assert_ne!(t.call(false, "GET", "/install/sssp_config.xml", None, Value::Null).await.0, 401);
        // ... but only at home: from outside, even signed in with a passkey, they are closed
        assert_eq!(t.call(true, "GET", "/install/sssp_config.xml", Some(&phone), Value::Null).await.0, 403);
        assert_eq!(t.call(true, "GET", "/renders/x.png", None, Value::Null).await.0, 403);
        // the web app sees the same pictures under /previews, signed in
        assert_eq!(t.call(true, "GET", "/previews/x.sim.jpg", None, Value::Null).await.0, 401);
        assert_eq!(t.call(true, "POST", "/api/v1/device/discover", None, json!({})).await.0, 403);
    }
}
