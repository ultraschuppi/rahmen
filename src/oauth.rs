//! OAuth for applications that speak MCP: they send the person to rahmen's sign-in instead of
//! asking for a token to paste.
//!
//! rahmen is both the protected resource (`/mcp`) and its own authorization server. The flow is
//! the one the MCP authorization spec asks for: the application finds the metadata from the 401
//! of `/mcp`, registers itself (or names a client metadata document), opens `/oauth/authorize` in
//! the person's browser with a PKCE challenge, the person signs in to rahmen as always (password
//! at home, passkey from outside) and says how far the application may reach, and the
//! application trades the code for a token at `/oauth/token`. What comes out is a row in
//! `tokens` like any other: listed in the web app, revocable there, and never able to manage
//! access. Access tokens last an hour and are renewed with a refresh token that changes on
//! every use.

use axum::extract::{ConnectInfo, Form, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::Json;
use base64::Engine;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;

use crate::db::now;
use crate::tokens::{self, Scope};
use crate::{auth, Shared};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS oauth_clients (
    client_id     TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    redirect_uris TEXT NOT NULL,
    created_at    INTEGER NOT NULL
);
"#;

const ACCESS_SECS: i64 = 3600;
const CODE_SECS: i64 = 300;
const PENDING_SECS: i64 = 900;
/// Applications that registered and never came back are forgotten after this long, and the
/// oldest go first when there are too many: registering is open to everyone who reaches the page.
const CLIENT_IDLE_DAYS: i64 = 30;
const MAX_CLIENTS: i64 = 200;
const REGISTRATIONS_PER_HOUR: u32 = 60;

struct Client {
    id: String,
    name: String,
    redirect_uris: Vec<String>,
}

/// A request the person is looking at, and a code that waits to be traded in.
#[derive(Clone)]
struct Grant {
    client_id: String,
    client_name: String,
    redirect_uri: String,
    state: Option<String>,
    challenge: String,
    scope: Scope,
    prefix: String,
    until: i64,
}

#[derive(Default)]
struct Mem {
    pending: HashMap<String, Grant>,
    codes: HashMap<String, Grant>,
}

fn mem() -> std::sync::MutexGuard<'static, Mem> {
    static MEM: std::sync::LazyLock<Mutex<Mem>> = std::sync::LazyLock::new(Default::default);
    let mut m = MEM.lock().unwrap_or_else(|e| e.into_inner());
    let t = now();
    m.pending.retain(|_, g| g.until > t);
    m.codes.retain(|_, g| g.until > t);
    // nobody gets to fill the memory with requests that are never answered
    if m.pending.len() > 500 {
        m.pending.clear();
    }
    m
}

/// `https://host[:port]` as the caller sees this server.
pub fn base(addr: SocketAddr, h: &HeaderMap) -> String {
    let o = auth::origin(addr, h);
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    let host = get("x-forwarded-host").or_else(|| get("host")).unwrap_or(&o.host).to_ascii_lowercase();
    format!("{}://{host}", if o.https { "https" } else { "http" })
}

/// The header that tells an application where to learn how to sign in.
pub fn challenge(addr: SocketAddr, h: &HeaderMap) -> String {
    format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"", base(addr, h))
}

const OPEN: [(header::HeaderName, &str); 2] = [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::CACHE_CONTROL, "no-store")];

pub async fn resource_metadata(ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    let b = base(addr, &h);
    (
        OPEN,
        Json(json!({
            "resource": format!("{b}/mcp"),
            "authorization_servers": [b],
            "scopes_supported": ["values", "tiles", "all"],
            "bearer_methods_supported": ["header"],
            "resource_name": "rahmen",
        })),
    )
        .into_response()
}

pub async fn server_metadata(ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap) -> Response {
    let b = base(addr, &h);
    (
        OPEN,
        Json(json!({
            "issuer": b,
            "authorization_endpoint": format!("{b}/oauth/authorize"),
            "token_endpoint": format!("{b}/oauth/token"),
            "registration_endpoint": format!("{b}/oauth/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": ["values", "tiles", "all"],
            "client_id_metadata_document_supported": true,
            "authorization_response_iss_parameter_supported": true,
        })),
    )
        .into_response()
}

fn oauth_error(status: StatusCode, code: &str, text: &str) -> Response {
    (status, OPEN, Json(json!({ "error": code, "error_description": text }))).into_response()
}

/// A redirect address an application may use: HTTPS, or this computer (any port).
fn redirect_ok(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || uri.contains('#') || uri.len() > 500 || uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    match scheme {
        "https" => true,
        "http" => loopback(authority),
        _ => false,
    }
}

fn loopback(authority: &str) -> bool {
    let host = if authority.starts_with('[') { authority.split(']').next().unwrap_or_default().trim_start_matches('[') } else { authority.rsplit_once(':').map_or(authority, |(h, _)| h) };
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}

/// Exact match; for an address on this computer the port may differ (it is picked at run time).
fn redirect_matches(registered: &str, asked: &str) -> bool {
    if registered == asked {
        return true;
    }
    let split = |u: &str| -> Option<(String, String)> {
        let rest = u.strip_prefix("http://")?;
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        loopback(authority).then(|| (if authority.starts_with('[') { authority.split(']').next().unwrap_or_default().to_string() } else { authority.rsplit_once(':').map_or(authority, |(h, _)| h).to_string() }, path.to_string()))
    };
    matches!((split(registered), split(asked)), (Some(a), Some(b)) if a == b)
}

fn clean(s: &str, max: usize) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(max).collect()
}

/// `POST /oauth/register` (RFC 7591): an application introduces itself. No secret is given out:
/// applications are public clients and prove themselves with PKCE.
pub async fn register(State(st): State<Shared>, body: axum::body::Bytes) -> Response {
    {
        static SEEN: Mutex<(i64, u32)> = Mutex::new((0, 0));
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let hour = now() / 3600;
        if seen.0 != hour {
            *seen = (hour, 0);
        }
        seen.1 += 1;
        if seen.1 > REGISTRATIONS_PER_HOUR {
            return oauth_error(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", "too many registrations, try again in an hour");
        }
    }
    let Ok(v) = serde_json::from_slice::<Value>(&body[..body.len().min(tokens::MAX_BODY)]) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_client_metadata", "not JSON");
    };
    let uris: Vec<String> = v["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if uris.is_empty() || uris.len() > 10 || !uris.iter().all(|u| redirect_ok(u)) {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris: 1 to 10 addresses, each https:// or http://localhost");
    }
    let name = Some(clean(v["client_name"].as_str().unwrap_or_default(), 40)).filter(|n| !n.is_empty()).unwrap_or_else(|| "MCP client".into());
    let id = tokens::random("rc_");
    {
        let c = st.db.conn();
        let _ = c.execute(
            "DELETE FROM oauth_clients WHERE created_at < ? AND client_id NOT IN (SELECT client_id FROM tokens WHERE client_id IS NOT NULL AND revoked_at IS NULL)",
            [now() - CLIENT_IDLE_DAYS * 86400],
        );
        let _ = c.execute("DELETE FROM oauth_clients WHERE client_id IN (SELECT client_id FROM oauth_clients ORDER BY created_at DESC LIMIT -1 OFFSET ?)", [MAX_CLIENTS - 1]);
        if let Err(e) = c.execute("INSERT INTO oauth_clients(client_id, name, redirect_uris, created_at) VALUES(?,?,?,?)", params![id, name, json!(uris).to_string(), now()]) {
            return oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", &e.to_string());
        }
    }
    (
        StatusCode::CREATED,
        OPEN,
        Json(json!({
            "client_id": id,
            "client_id_issued_at": now(),
            "client_name": name,
            "redirect_uris": uris,
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        })),
    )
        .into_response()
}

/// The application behind a client id: one that registered here, or a client metadata document
/// (the id is then the HTTPS address of a JSON file that names the application).
fn client(st: &Shared, id: &str, fetch: bool) -> Result<Client, String> {
    let row: Option<(String, String)> = st.db.conn().query_row("SELECT name, redirect_uris FROM oauth_clients WHERE client_id=?", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten();
    if let Some((name, uris)) = row {
        return Ok(Client { id: id.to_string(), name, redirect_uris: serde_json::from_str(&uris).unwrap_or_default() });
    }
    let host = id.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or_default();
    // a document somewhere on the internet, never something in the home network
    let public = host.contains('.') && !host.contains(':') && !host.contains('@') && host.parse::<std::net::IpAddr>().is_err() && !host.ends_with(".local") && !host.ends_with(".box") && !host.ends_with(".lan");
    if !public || !id[8 + host.len()..].starts_with('/') || id.len() > 300 {
        return Err(tr!("rahmen does not know this application. Please start again in the application.", "rahmen kennt diese Anwendung nicht. Bitte in der Anwendung neu beginnen."));
    }
    if !fetch {
        return Err(tr!("Please start again in the application.", "Bitte in der Anwendung neu beginnen."));
    }
    // the name check above cannot see what the name resolves to: the guard does
    let agent = crate::sources::guard::agent_public(0, 8);
    let mut resp = agent.get(id).call().map_err(|e| {
        let e = crate::sources::guard::explain(&e);
        tr!("The application’s description could not be loaded: {e}", "Die Beschreibung der Anwendung ließ sich nicht laden: {e}")
    })?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        return Err(tr!("The application’s description could not be loaded: HTTP {status}", "Die Beschreibung der Anwendung ließ sich nicht laden: HTTP {status}"));
    }
    let text = resp.body_mut().with_config().limit(64 * 1024).read_to_string().map_err(|e| tr!("The application’s description could not be loaded: {e}", "Die Beschreibung der Anwendung ließ sich nicht laden: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|_| tr!("The application’s description is not valid.", "Die Beschreibung der Anwendung ist nicht gültig."))?;
    if v["client_id"].as_str() != Some(id) {
        return Err(tr!("The application’s description belongs to another application.", "Die Beschreibung der Anwendung gehört zu einer anderen Anwendung."));
    }
    let uris: Vec<String> = v["redirect_uris"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).filter(|u| redirect_ok(u)).take(10).collect()).unwrap_or_default();
    let name = Some(clean(v["client_name"].as_str().unwrap_or_default(), 40)).filter(|n| !n.is_empty()).unwrap_or_else(|| host.to_string());
    Ok(Client { id: id.to_string(), name, redirect_uris: uris })
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Back to the application with an answer in the query.
fn back(redirect_uri: &str, issuer: &str, state: Option<&str>, answer: &[(&str, &str)]) -> Response {
    let mut url = format!("{redirect_uri}{}iss={}", if redirect_uri.contains('?') { '&' } else { '?' }, enc(issuer));
    for (k, v) in answer.iter().copied().chain(state.map(|s| ("state", s))) {
        url.push_str(&format!("&{k}={}", enc(v)));
    }
    Redirect::to(&url).into_response()
}

fn page(status: StatusCode, title: &str, body: &str) -> Response {
    let html = format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{title} – rahmen</title>
<style>body{{font:17px/1.45 system-ui,sans-serif;margin:0;background:#f4f1ea;color:#1c1b19}}main{{max-width:30rem;margin:8vh auto;padding:1.5rem;background:#fff;border-radius:14px;box-shadow:0 1px 6px #0002}}
h1{{font-size:1.3rem;margin:0 0 1rem}}label{{display:block;margin:.5rem 0;padding:.6rem .8rem;border:1px solid #d8d3c8;border-radius:10px}}small{{display:block;color:#6b665c}}
input[type=text]{{font:inherit;width:100%;box-sizing:border-box;padding:.5rem;border:1px solid #d8d3c8;border-radius:8px}}
.row{{display:flex;gap:.6rem;margin-top:1.2rem}}button{{font:inherit;flex:1;padding:.7rem;border-radius:10px;border:1px solid #1c1b19;background:#fff;cursor:pointer}}button.go{{background:#1c1b19;color:#fff}}code{{word-break:break-all}}
@media(prefers-color-scheme:dark){{body{{background:#161513;color:#eee9df}}main{{background:#22201d}}label,input[type=text]{{border-color:#4a463f;background:#22201d;color:inherit}}small{{color:#a8a296}}button{{background:#22201d;color:#eee9df;border-color:#eee9df}}button.go{{background:#eee9df;color:#161513}}}}</style>
</head><body><main><h1>{title}</h1>{body}</main></body></html>"#
    );
    (status, [(header::CACHE_CONTROL, "no-store"), (header::HeaderName::from_static("x-frame-options"), "DENY")], Html(html)).into_response()
}

fn refuse(text: &str) -> Response {
    page(StatusCode::BAD_REQUEST, &tr!("This did not work", "Das hat nicht geklappt"), &format!("<p>{}</p>", esc(text)))
}

/// `GET /oauth/authorize`: the page an application opens in the person's browser.
pub async fn authorize(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let get = |k: &str| q.get(k).map(String::as_str).filter(|v| !v.is_empty());
    let (Some(client_id), Some(redirect_uri)) = (get("client_id"), get("redirect_uri")) else {
        return refuse(&tr!("The application did not say who it is.", "Die Anwendung hat nicht gesagt, wer sie ist."));
    };
    if !auth::signed_in(&st, addr, &h) {
        // sign in with the web app's own page, then come back here
        return page(
            StatusCode::OK,
            &tr!("Please sign in", "Bitte anmelden"),
            "<script>sessionStorage.setItem('rahmen.next', location.pathname + location.search); location.replace('/#/anmelden');</script>",
        );
    }
    // from here the person is signed in: only now is a client metadata document fetched
    let (st2, id2) = (st.clone(), client_id.to_string());
    let lang = crate::i18n::lang();
    let client = match tokio::task::spawn_blocking(move || crate::i18n::scope_sync(lang, || client(&st2, &id2, true))).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => return refuse(&e),
        Err(_) => return refuse(&tr!("Something went wrong. Please try again.", "Etwas ist schiefgegangen. Bitte noch einmal versuchen.")),
    };
    // a wrong address is never redirected to: the answer would go to somebody else
    if !redirect_ok(redirect_uri) || !client.redirect_uris.iter().any(|r| redirect_matches(r, redirect_uri)) {
        return refuse(&tr!("The application named an address for the way back that it did not register.", "Die Anwendung nennt für den Rückweg eine Adresse, die sie nicht angemeldet hat."));
    }
    let issuer = base(addr, &h);
    let state = get("state");
    if get("response_type") != Some("code") {
        return back(redirect_uri, &issuer, state, &[("error", "unsupported_response_type")]);
    }
    let challenge = match (get("code_challenge"), get("code_challenge_method")) {
        (Some(c), Some("S256")) if (43..=128).contains(&c.len()) => c,
        _ => return back(redirect_uri, &issuer, state, &[("error", "invalid_request"), ("error_description", "PKCE with S256 is required")]),
    };
    if let Some(r) = get("resource") {
        if r.trim_end_matches('/') != format!("{issuer}/mcp") && r.trim_end_matches('/') != issuer {
            return back(redirect_uri, &issuer, state, &[("error", "invalid_target"), ("error_description", "resource must be this server's /mcp")]);
        }
    }
    // what it asks for at most; the person may give less
    // an upload key is made in the web app only, never handed to an application
    let asked = get("scope").and_then(|s| s.split_whitespace().filter_map(Scope::parse).filter(|s| *s != Scope::Upload).max()).unwrap_or(Scope::Values);
    let id = tokens::random("");
    let grant = Grant {
        client_id: client.id.clone(),
        client_name: client.name.clone(),
        redirect_uri: redirect_uri.to_string(),
        state: state.map(str::to_string),
        challenge: challenge.to_string(),
        scope: asked,
        prefix: String::new(),
        until: now() + PENDING_SECS,
    };
    mem().pending.insert(id.clone(), grant);

    let to = redirect_uri.split("://").nth(1).and_then(|r| r.split(['/', '?']).next()).unwrap_or_default();
    let option = |scope: Scope, title: String, about: String| {
        if scope > asked {
            return String::new();
        }
        // nothing is ticked: how far an application reaches is the person's decision, not a default
        format!(r#"<label><input type="radio" name="scope" value="{}" required> {}<small>{}</small></label>"#, scope.name(), esc(&title), esc(&about))
    };
    let (who, to) = (esc(&client.name), esc(to));
    let body = format!(
        r#"<p>{intro}</p><form method="post" action="/oauth/authorize"><input type="hidden" name="id" value="{id}">
{values}{tiles}{all}
<label>{prefix_title}<small>{prefix_about}</small><input type="text" name="prefix" placeholder="work." maxlength="40" autocapitalize="off" autocomplete="off"></label>
<p><small>{note}</small></p>
<div class="row"><button name="decision" value="deny">{deny}</button><button class="go" name="decision" value="allow">{allow}</button></div></form>"#,
        intro = tr!("<b>{who}</b> wants to work with your rahmen. It returns to <code>{to}</code>.", "<b>{who}</b> möchte mit eurem rahmen arbeiten. Zurück geht es zu <code>{to}</code>."),
        values = option(Scope::Values, tr!("Update tiles", "Kacheln aktualisieren"), tr!("New values for tiles of its own that exist already.", "Neue Werte für eigene Kacheln, die es schon gibt.")),
        tiles = option(Scope::Tiles, tr!("Create and manage tiles", "Kacheln anlegen und verwalten"), tr!("Create, change and delete tiles of its own.", "Eigene Kacheln anlegen, ändern und löschen.")),
        all = option(
            Scope::All,
            tr!("Everything without secrets", "Alles ohne Geheimnisse"),
            tr!(
                "Every tile, the pages and schedules of the small panels, your pictures (see, add, delete, choose what comes next), the frame's programme and the settings. Not: calendar links, school logins, installing and updating, pairing devices, password, passkeys, tokens.",
                "Alle Kacheln, Seiten und Zeitpläne der kleinen Panels, eure Bilder (ansehen, hinzufügen, löschen, das nächste bestimmen), das Programm des Rahmens und die Einstellungen. Nicht: Kalender-Links, Schul-Logins, Installieren und Aktualisieren, Geräte koppeln, Passwort, Passkeys, Tokens."
            ),
        ),
        prefix_title = tr!("Only tiles whose name starts with (optional)", "Nur Kacheln, deren Name so beginnt (optional)"),
        prefix_about = tr!("Keeps it to one area, e.g. work.", "Hält sie in einem Bereich, z. B. work."),
        note = tr!("You can take this back any time in the web app under Settings › Access.", "Das lässt sich jederzeit in der Web-App unter Einstellungen › Zugang zurücknehmen."),
        deny = tr!("Deny", "Ablehnen"),
        allow = tr!("Allow", "Erlauben"),
    );
    page(StatusCode::OK, &tr!("Allow access?", "Zugriff erlauben?"), &body)
}

/// `POST /oauth/authorize`: the person's answer.
pub async fn decide(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    if !auth::signed_in(&st, addr, &h) {
        return refuse(&tr!("Please sign in.", "Bitte anmelden."));
    }
    // only this server's own page may send the answer (browsers name the page on every form)
    let issuer = base(addr, &h);
    if h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(issuer.as_str()) {
        return refuse(&tr!("This answer did not come from rahmen’s own page.", "Diese Antwort kam nicht von der Seite von rahmen."));
    }
    let Some(mut g) = f.get("id").and_then(|id| mem().pending.remove(id)) else {
        return refuse(&tr!("This request has expired. Please start again in the application.", "Diese Anfrage ist abgelaufen. Bitte in der Anwendung neu beginnen."));
    };
    if f.get("decision").map(String::as_str) != Some("allow") {
        return back(&g.redirect_uri, &issuer, g.state.as_deref(), &[("error", "access_denied")]);
    }
    // never more than was asked for
    let Some(chosen) = f.get("scope").and_then(|s| Scope::parse(s)).filter(|s| *s != Scope::Upload) else {
        return refuse(&tr!("Please choose how far the application may reach.", "Bitte wählen, wie weit die Anwendung reichen darf."));
    };
    g.scope = chosen.min(g.scope);
    g.prefix = f.get("prefix").map(|p| p.trim().to_ascii_lowercase()).unwrap_or_default();
    if !tokens::valid_prefix(&g.prefix) {
        return refuse(&tr!("The prefix may contain a-z, 0-9, '.', '_' and '-'.", "Der Anfang darf a-z, 0-9, '.', '_' und '-' enthalten."));
    }
    g.until = now() + CODE_SECS;
    let code = tokens::random("");
    let (name, scope) = (&g.client_name, g.scope.name());
    st.db.event("info", &trh!("Access allowed for “{name}” (scope {scope})", "Zugriff für „{name}“ erlaubt (Umfang {scope})"), None);
    let (uri, state) = (g.redirect_uri.clone(), g.state.clone());
    mem().codes.insert(code.clone(), g);
    back(&uri, &issuer, state.as_deref(), &[("code", &code)])
}

fn token_answer(access: &str, refresh: &str, scope: Scope) -> Response {
    (
        OPEN,
        Json(json!({ "access_token": access, "token_type": "Bearer", "expires_in": ACCESS_SECS, "refresh_token": refresh, "scope": scope.name() })),
    )
        .into_response()
}

/// `POST /oauth/token`: a code or a refresh token becomes an access token.
pub async fn token(State(st): State<Shared>, Form(f): Form<HashMap<String, String>>) -> Response {
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
    let invalid = |text: &str| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", text);
    match get("grant_type") {
        "authorization_code" => {
            let Some(g) = mem().codes.remove(get("code")) else { return invalid("unknown or expired code") };
            let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(get("code_verifier").as_bytes()));
            if g.client_id != get("client_id") || g.redirect_uri != get("redirect_uri") || proof != g.challenge {
                return invalid("client, redirect_uri or code_verifier do not match");
            }
            match tokens::create_oauth(&st.db, &g.client_name, g.scope, &g.prefix, &g.client_id, ACCESS_SECS) {
                Ok((access, refresh)) => token_answer(&access, &refresh, g.scope),
                Err(e) => oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", &e),
            }
        }
        "refresh_token" => match tokens::refresh_oauth(&st.db, get("refresh_token"), get("client_id"), ACCESS_SECS) {
            Some((t, access, refresh)) => token_answer(&access, &refresh, t.scope),
            None => invalid("unknown refresh token"),
        },
        _ => oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "authorization_code or refresh_token"),
    }
}

/// Browsers ask before they send JSON or forms across origins.
pub async fn preflight() -> Response {
    (
        StatusCode::NO_CONTENT,
        [(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"), (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS"), (header::ACCESS_CONTROL_ALLOW_HEADERS, "content-type, mcp-protocol-version")],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_addresses() {
        assert!(redirect_ok("https://claude.ai/api/mcp/auth_callback") && redirect_ok("http://localhost:3334/callback") && redirect_ok("http://127.0.0.1/cb") && redirect_ok("http://[::1]:9/cb"));
        for bad in ["http://example.com/cb", "javascript:alert(1)", "https://", "https://user@evil.example/cb", "https://a.example/cb#x", "ftp://localhost/x", "http://localhost.evil.example/cb"] {
            assert!(!redirect_ok(bad), "{bad}");
        }
        assert!(redirect_matches("http://localhost/callback", "http://localhost:52110/callback"));
        assert!(redirect_matches("http://127.0.0.1:1/cb", "http://127.0.0.1:2/cb"));
        assert!(!redirect_matches("http://localhost/callback", "http://localhost:1/other"));
        assert!(!redirect_matches("https://a.example/cb", "https://a.example:444/cb"));
        assert!(!redirect_matches("http://localhost/cb", "http://127.0.0.1/cb"));
    }

    #[test]
    fn answers_are_encoded() {
        assert_eq!(enc("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(esc("<b a=\"1\">&'"), "&lt;b a=&quot;1&quot;&gt;&amp;&#39;");
    }
}
