//! rahmen: home server for a Samsung EM32DX colour e-paper photo frame.
//!
//! One binary: serves the panel (Tesserae-compatible device API, so the tesserae.em32dx
//! panel app works unchanged), prepares the pictures, and serves the web app for the phones.

#[macro_use]
mod i18n;
mod api;
mod board;
mod cli;
mod auth;
mod cutout;
mod info;
mod inks;
mod db;
mod device;
mod discover;
mod firmware;
mod installer;
mod holidays;
mod library;
mod net;
mod oauth;
mod ops;
mod pages;
mod panels;
mod picture;
mod recipe_import;
mod recipes;
mod render;
mod sched;
mod settings;
mod source_check;
mod sources;
mod straighten;
mod samsung;
mod tailscale;
mod tiles;
mod tizen;
mod tokens;
mod update;
mod webcam;

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use clap::Parser;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(version, about = "Home server for a Samsung EM32DX e-paper photo frame")]
struct Args {
    /// Folder for the photos, the database and the prepared frames.
    #[arg(long, env = "RAHMEN_DATA", default_value = "./rahmen-data")]
    data: PathBuf,
    /// Address to listen on. The panel and the phones must reach it on the LAN.
    #[arg(long, env = "RAHMEN_LISTEN", default_value = "0.0.0.0:8765")]
    listen: SocketAddr,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(clap::Subcommand)]
enum Cmd {
    /// Set a new password for the web app (asks for it twice; ends all password sign-ins).
    SetPassword,
    /// Load the newest version from GitHub and put it in place (then restarts the service).
    Update,
    /// Add pictures from files or folders (folders with their subfolders), e.g. from a USB stick.
    Import {
        /// Picture files or folders
        #[arg(required = true)]
        paths: Vec<PathBuf>,
    },
    /// Use a rahmen server from a shell: tiles, panels and their pages (needs an access token).
    /// `rahmen api` lists the operations, `rahmen api tiles_set key=work.open value=12` runs one.
    Api(cli::ApiArgs),
    /// Access tokens for scripts and agents (on the server itself; the web app can do the same).
    Token {
        #[command(subcommand)]
        cmd: TokenCmd,
    },
}

#[derive(clap::Subcommand)]
pub enum TokenCmd {
    /// Make a token and print it once.
    Create {
        /// What it is for, e.g. "work laptop"
        name: String,
        /// upload (add pictures only, for a phone), values (update tiles), tiles (also create and delete them) or all
        #[arg(long, default_value = "tiles")]
        scope: String,
        /// Only keys that start with this, e.g. "work."
        #[arg(long, default_value = "")]
        prefix: String,
    },
    /// Show the tokens that work: number, scope, prefix, name.
    List,
    /// Make a token stop working.
    Revoke { id: i64 },
}

pub struct AppState {
    pub db: db::Db,
    pub paths: library::Paths,
    pub port: u16,
    pub auth: auth::Auth,
}
pub type Shared = Arc<AppState>;

/// Lets the panel app run in desktop Chrome against this server (its simulation mode).
async fn cors(req: Request, next: Next) -> Response {
    let pre = req.method() == Method::OPTIONS;
    let mut resp = if pre { StatusCode::NO_CONTENT.into_response() } else { next.run(req).await };
    let h = resp.headers_mut();
    h.insert("access-control-allow-origin", "*".parse().unwrap());
    h.insert("access-control-allow-headers", "*".parse().unwrap());
    h.insert("access-control-allow-methods", "GET, POST, PUT, PATCH, DELETE, OPTIONS".parse().unwrap());
    h.insert(
        "access-control-expose-headers",
        "ETag, Retry-After, X-Tesserae-Device-Id, X-Tesserae-Device-Id-Changed".parse().unwrap(),
    );
    resp
}

macro_rules! asset {
    ($file:literal, $mime:literal) => {
        get(|| async { ([("content-type", $mime), ("cache-control", "no-cache")], include_str!(concat!("../web/", $file))) })
    };
}

/// Largest body the routes for scripts, agents and OAuth take.
const SMALL_BODY: usize = 64 * 1024;

pub fn app(state: Shared) -> Router {
    let device = Router::new()
        .route("/api/v1/device/discover", post(device::discover))
        .route("/api/v1/device/register", post(device::register))
        .route("/api/v1/device/{id}/frame", get(device::frame))
        .route("/api/v1/device/{id}/firmware", get(device::firmware))
        .route("/api/v1/device/{id}/status", post(device::status))
        .route("/api/v1/device/{id}/log", post(device::log))
        .route("/renders/{name}", get(device::renders))
        .route("/install/{name}", get(device::install))
        .route("/picture/{file}", get(picture::serve))
        .route_layer(middleware::from_fn(auth::lan_only))
        .layer(middleware::from_fn(cors));

    let ui = Router::new()
        .route("/api/state", get(api::state))
        .route("/api/programme", get(api::programme))
        .route("/api/slots/{key}/{action}", post(api::slot_action))
        .route("/api/photos", get(api::photos).post(api::upload))
        .route("/api/photos/{id}", get(api::photo).patch(api::photo_patch).delete(api::photo_delete))
        .route("/api/photos/{id}/restore", post(api::photo_restore))
        .route("/api/photos/{id}/next", post(api::photo_next))
        .route("/api/photos/{id}/tilt", get(api::photo_tilt))
        .route("/api/photos/{id}/cutouts", get(api::cutouts).post(api::cutout_add))
        .route("/api/photos/{id}/cutouts/suggest", post(api::cutouts_suggest))
        .route("/api/photos/{id}/reviewed", post(api::photo_reviewed))
        .route("/api/webcams", post(api::webcam_add))
        .route("/api/webcams/{id}", axum::routing::patch(api::webcam_patch))
        .route("/api/webcams/{id}/refresh", post(api::webcam_refresh))
        .route("/api/cutouts/{id}", axum::routing::patch(api::cutout_patch).delete(api::cutout_delete))
        .route("/api/settings", get(api::settings_get).put(api::settings_put))
        .route("/api/info/status", get(api::info_status))
        .route("/api/info/refresh", post(api::info_refresh))
        .route("/api/info/geocode", post(api::info_geocode))
        .route("/api/info/untis-test", post(api::info_untis_test))
        .route("/api/info/calendar-test", post(api::info_calendar_test))
        .route("/api/info/ski-search", post(api::info_ski_search))
        .route("/api/info/untis-schools", post(api::info_untis_schools))
        .route("/api/info/waste-providers", get(api::info_waste_providers))
        .route("/api/holidays/places", get(api::holiday_places))
        .route("/api/info/waste-towns", post(api::info_waste_towns))
        .route("/api/info/waste-streets", post(api::info_waste_streets))
        .route("/api/info/waste-feed", post(api::info_waste_feed))
        .route("/api/occasions", get(api::occasions).post(|s, b| api::occasion_save(s, None, b)))
        .route(
            "/api/occasions/{id}",
            axum::routing::put(|s, p, b| api::occasion_save(s, Some(p), b)).delete(api::occasion_delete),
        )
        .route("/api/panels/{id}/{action}", post(api::panel_action))
        .route("/api/installer", post(api::installer))
        .route("/api/installer/expect", post(api::installer_expect).delete(api::installer_expect_no_more))
        .route("/installer/tools/{version}/{file}", get(api::installer_tool))
        .route("/installer/{file}", get(api::installer_file))
        .route("/api/pairing-code", post(api::pairing_code))
        .route("/api/package", post(api::package_upload))
        .route("/api/frame-app", get(api::frame_app))
        .route("/api/frame-app/duid", post(api::frame_duid))
        .route("/api/frame-app/samsung", post(api::samsung_start))
        .route("/api/frame-app/certificate", post(api::frame_cert_upload).delete(api::frame_cert_delete))
        .route("/api/log", get(api::log))
        .route("/api/update", get(api::update_check).post(api::update_apply))
        .route("/api/update/auto", post(api::update_auto))
        .route("/api/source-check", get(api::source_check).post(api::source_check_switch))
        .route("/api/source-check/run", post(api::source_check_run))
        .route("/api/battery", get(api::battery_history))
        .route("/photos/{id}/thumb", get(api::thumb))
        .route("/photos/{id}/image", get(api::photo_image))
        .route("/photos/{id}/preview", get(api::photo_preview))
        .route("/test-pattern", get(api::test_pattern_preview))
        .route("/info-preview", get(api::info_preview))
        .route("/share", post(api::share))
        // the web app's view of the prepared frames (the panel itself uses /renders, LAN only)
        .route("/previews/{name}", get(device::renders))
        .merge(
            // what scripts and agents send is small: not the 200 MB that picture uploads may have
            Router::new()
                .route("/api/op", get(ops::index))
                .route("/api/op/{name}", post(ops::http))
                .route("/api/tiles", get(ops::tile_list))
                .route("/api/tiles/{key}", get(ops::tile_get).put(ops::tile_put).delete(ops::tile_delete))
                .route("/mcp", post(ops::mcp).get(ops::mcp_get))
                .layer(DefaultBodyLimit::max(SMALL_BODY)),
        )
        .route("/api/auth/code", post(auth::new_code))
        .route("/api/auth/access", get(auth::access))
        .route("/api/auth/outside", get(auth::outside))
        .route("/api/auth/passkeys/{id}", axum::routing::delete(auth::passkey_delete))
        .route("/api/auth/password", post(auth::change_password))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth::require));

    // open to everyone: the page itself and signing in
    let public = Router::new()
        .route("/frame-cert/samsung", post(api::samsung_finish))
        .route("/frame-cert/{file}", get(api::samsung_helper))
        .route("/api/auth", get(auth::status))
        // how applications that speak MCP sign in (oauth.rs)
        .route("/.well-known/oauth-protected-resource", get(oauth::resource_metadata).options(oauth::preflight))
        .route("/.well-known/oauth-protected-resource/mcp", get(oauth::resource_metadata).options(oauth::preflight))
        .route("/.well-known/oauth-authorization-server", get(oauth::server_metadata).options(oauth::preflight))
        .merge(
            Router::new()
                .route("/oauth/register", post(oauth::register).options(oauth::preflight))
                .route("/oauth/authorize", get(oauth::authorize).post(oauth::decide))
                .route("/oauth/token", post(oauth::token).options(oauth::preflight))
                .layer(DefaultBodyLimit::max(SMALL_BODY)),
        )
        .route("/api/auth/setup", post(auth::setup))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/passkey/register-options", post(auth::register_options))
        .route("/api/auth/passkey/register", post(auth::register))
        .route("/api/auth/passkey/login-options", post(auth::login_options))
        .route("/api/auth/passkey/login", post(auth::passkey_login))
        .route("/", asset!("index.html", "text/html; charset=utf-8"))
        .route("/app.js", asset!("app.js", "text/javascript; charset=utf-8"))
        .route("/app.css", asset!("app.css", "text/css; charset=utf-8"))
        .route("/sw.js", asset!("sw.js", "text/javascript; charset=utf-8"))
        .route("/manifest.webmanifest", asset!("manifest.webmanifest", "application/manifest+json"))
        .route("/icon.svg", asset!("icon.svg", "image/svg+xml"))
        .route("/icon-192.png", get(|| async { ([("content-type", "image/png"), ("cache-control", "max-age=86400")], api::icon_png(192)) }))
        .route("/icon-512.png", get(|| async { ([("content-type", "image/png"), ("cache-control", "max-age=86400")], api::icon_png(512)) }));

    device
        .merge(ui)
        .merge(public)
        .layer(DefaultBodyLimit::max(200 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), language))
        .with_state(state)
}

/// Every request runs in the language its browser asks for (`tr!`). The first browser also
/// presets the household language (picture and log) while none has been chosen.
async fn language(axum::extract::State(st): axum::extract::State<Shared>, req: Request, next: Next) -> axum::response::Response {
    let l = i18n::of_headers(req.headers());
    if !i18n::household_chosen() && req.uri().path().starts_with("/api/") && (req.headers().contains_key("x-lang") || req.headers().contains_key(axum::http::header::ACCEPT_LANGUAGE)) {
        let mut s = st.db.settings();
        if s.language.is_empty() {
            s.language = l.code().to_string();
            if st.db.save_settings(&s).is_ok() {
                st.db.event("info", &trh!("Language set to English", "Sprache auf Deutsch gestellt"), None);
            }
        }
    }
    i18n::scope(l, next.run(req)).await
}

/// Logs once when an approved frame stays silent past its planned wake, and once more
/// when it reports again, so an outage shows up in the event list and the web app.
fn watch_wakes(st: &Shared, tz: chrono_tz::Tz, missed: &mut std::collections::HashSet<(String, i64)>) {
    let t = db::now();
    let clock = |at: i64| {
        chrono::DateTime::from_timestamp(at, 0).map(|d| d.with_timezone(&tz).format("%H:%M").to_string()).unwrap_or_default()
    };
    for d in st.db.devices().into_iter().filter(|d| d.approved) {
        let name = d.name.clone().unwrap_or_else(|| d.device_id.clone());
        if let Some(w) = d.next_wake {
            let key = (d.device_id.clone(), w);
            if d.missed_wake(t) && !missed.contains(&key) {
                st.db.event(
                    "warn",
                    &{
                        let at = clock(w);
                        trh!(
                            "Frame {name} did not report at its planned wake time {at}. Check the Wi-Fi and power of frame and server.",
                            "Rahmen {name} hat sich zur geplanten Weckzeit {at} nicht gemeldet. WLAN und Stromversorgung von Rahmen und Server prüfen."
                        )
                    },
                    Some(&d.device_id),
                );
                missed.insert(key);
            }
        }
        let back: Vec<_> = missed.iter().filter(|(id, w)| *id == d.device_id && d.last_seen.unwrap_or(0) >= *w).cloned().collect();
        if !back.is_empty() {
            st.db.event("info", &trh!("Frame {name} is reporting again", "Rahmen {name} meldet sich wieder"), Some(&d.device_id));
            for k in back {
                missed.remove(&k);
            }
        }
    }
}

fn worker(st: Shared) {
    tokio::spawn(async move {
        let mut n: u64 = 0;
        // (device_id, planned wake) pairs already reported as missed
        let missed = Arc::new(std::sync::Mutex::new(std::collections::HashSet::<(String, i64)>::new()));
        loop {
            let st2 = st.clone();
            let missed2 = missed.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let sc = sched::Sched::new(&st2.db);
                sources::refresh(&st2.db, &sc.s, sc.tz, false);
                sc.prepare_ahead(&st2.paths);
                watch_wakes(&st2, sc.tz, &mut missed2.lock().unwrap());
                if n % 10 == 0 {
                    if let Err(e) = tizen::ensure_package(&st2.db, &st2.paths, api::server_url(st2.port).as_deref()) {
                        tracing::warn!("frame app not built: {e:#}");
                    }
                }
                if n % 60 == 0 {
                    library::purge_trash(&st2.db, &st2.paths);
                    tiles::purge_trash(&st2.db);
                    // the firmware that belongs to this version, for the kinds of panels here
                    let devices = st2.db.devices();
                    let kinds = panels::ALL.iter().filter(|p| p.firmware).map(|p| p.kind).filter(|k| devices.iter().any(|d| d.approved && d.kind.as_deref() == Some(k))).collect();
                    firmware::keep_current(&st2, kinds);
                    sc.prune_renders(&st2.paths);
                }
                source_check::tick(&st2);
                if update::nightly(&st2.db, &st2.paths.data, sc.tz) {
                    // systemd starts the new program
                    std::process::exit(0);
                }
            })
            .await;
            n += 1;
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        // the log goes to stderr: what a command prints (a new token) stays clean for a script
        .with_writer(std::io::stderr)
        .init();
    let mut args = Args::parse();
    // a client of some server, not a server: no data folder is touched
    if let Some(Cmd::Api(a)) = &args.cmd {
        return cli::run(a);
    }
    // `sudo rahmen set-password` on a Pi: no RAHMEN_DATA, no ./rahmen-data, but the installed
    // service's data folder exists – use that rather than start an empty database here.
    let installed = PathBuf::from("/var/lib/rahmen");
    if std::env::var_os("RAHMEN_DATA").is_none() && args.data == PathBuf::from("./rahmen-data") && !args.data.exists() && installed.join("rahmen.db").exists() {
        args.data = installed;
    }
    let paths = library::Paths::new(&args.data)?;
    let db = db::Db::open(&args.data.join("rahmen.db"))?;
    // sets the household language as a side effect
    let _ = db.settings();
    net::load(&db);
    if let Some(Cmd::SetPassword) = args.cmd {
        return auth::set_password_cli(&db);
    }
    if let Some(Cmd::Update) = args.cmd {
        return update::cli(&args.data, &db);
    }
    if let Some(Cmd::Import { paths: files }) = &args.cmd {
        return library::import_cli(&db, &paths, files);
    }
    if let Some(Cmd::Token { cmd }) = &args.cmd {
        return tokens::cli(&db, cmd);
    }
    let state = Arc::new(AppState { db, paths, port: args.listen.port(), auth: auth::Auth::default() });
    let (ver, listen) = (env!("CARGO_PKG_VERSION"), args.listen);
    state.db.event("info", &trh!("rahmen {ver} started on {listen}", "rahmen {ver} gestartet auf {listen}"), None);
    worker(state.clone());
    tokio::spawn(discover::serve(args.listen, state.clone()));
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    tracing::info!("open http://{} in a browser", args.listen);
    axum::serve(listener, app(state).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
