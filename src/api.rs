//! JSON API for the web app (the PWA on the phones).

use axum::extract::{Multipart, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use chrono::{Datelike, NaiveDate};
use rand::Rng;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::cutout;
use crate::info;
use crate::db::{now, Crop, Occasion, Photo};
use crate::library::{self, Added};
use crate::render;
use crate::sched::{Sched, SlotAt};
use crate::settings::{mounts, states, Settings, MOUNTS};
use crate::sources;
use crate::Shared;

pub struct ApiError(StatusCode, String);
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}
impl<E: std::fmt::Display> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}
impl ApiError {
    /// Status and text, for callers that answer in another shape (`ops.rs`).
    pub(crate) fn parts(self) -> (StatusCode, String) {
        (self.0, self.1)
    }
}
fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}
fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, tr!("not found", "nicht gefunden"))
}
type R = Result<Response, ApiError>;

/// Runs `f` on a blocking thread, in the request's language (texts made there follow the browser).
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, ApiError> {
    let l = crate::i18n::lang();
    let h = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || h.block_on(crate::i18n::scope(l, async move { f() })))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub(crate) fn photo_json(p: &Photo) -> Value {
    let mut v = serde_json::to_value(p).unwrap_or_default();
    v["thumb"] = json!(format!("/photos/{}/thumb?v={}", p.id, p.rev));
    v
}

const WEEKDAYS: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
const WEEKDAYS_EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn day_label(sc: &Sched, date: &str) -> String {
    let Ok(d) = NaiveDate::parse_from_str(date, "%Y-%m-%d") else { return date.into() };
    let today = sc.date_of(now());
    let wd = d.weekday().num_days_from_monday() as usize;
    match (d - today).num_days() {
        0 => tr!("Today", "Heute"),
        1 => tr!("Tomorrow", "Morgen"),
        -1 => tr!("Yesterday", "Gestern"),
        _ => match crate::i18n::lang() {
            crate::i18n::Lang::De => format!("{} {}.{}.", WEEKDAYS[wd], d.day(), d.month()),
            crate::i18n::Lang::En => format!("{} {} {}", WEEKDAYS_EN[wd], d.day(), MONTHS_EN[d.month0() as usize]),
        },
    }
}

/// kv: the render key the frame fetched last, i.e. what it shows now.
pub const KV_SHOWN: &str = "frame.shown";

pub(crate) fn slot_json(sc: &Sched, st: &Shared, slot: &SlotAt, photo: Option<&Photo>) -> Value {
    let row = sc.db.slot(&slot.key);
    let occ = row.as_ref().and_then(|r| r.occasion_id).and_then(|id| sc.db.occasions().into_iter().find(|o| o.id == id));
    let key = photo.map(|p| sc.slot_render_key(slot, p));
    let preview = key
        .as_ref()
        .and_then(|key| st.paths.renders.join(format!("{key}.sim.jpg")).exists().then(|| format!("/previews/{key}.sim.jpg")));
    // false while the frame still shows an older picture for this slot (until it wakes up)
    let on_frame = key.as_ref().zip(sc.db.get_kv(KV_SHOWN)).map(|(k, shown)| *k == shown);
    json!({
        "key": slot.key, "ts": slot.ts, "time": slot.time, "date": slot.date, "info": slot.info,
        "day": day_label(sc, &slot.date),
        "photo": photo.map(photo_json),
        "pinned": row.as_ref().is_some_and(|r| r.pinned),
        "served": row.as_ref().is_some_and(|r| r.served_at.is_some()),
        "occasion": occ.map(|o| json!({"id": o.id, "name": o.name, "text": o.text})),
        "preview": preview,
        "on_frame": on_frame,
    })
}

/// Rough battery life: each wake costs ~1.15 %, plus ~0.5 %/day asleep (measured by tesserae.em32dx).
fn battery_estimate(s: &Settings) -> Value {
    let per_week = s.schedule.weekday.len() * 5 + s.schedule.weekend.len() * 2;
    let per_day = sources::battery_pct_per_day(s);
    json!({ "wakes_per_week": per_week, "pct_per_day": per_day, "weeks": 90.0 / per_day / 7.0 })
}

/// The address the frame app talks to (see `net`).
pub(crate) fn server_url(port: u16) -> Option<String> {
    crate::net::server_url(port)
}

pub async fn state(State(st): State<Shared>) -> R {
    let st2 = st.clone();
    let v = blocking(move || {
        let sc = Sched::new(&st2.db);
        let t = now();
        let cur = sc.frame_slot(t).map(|s| {
            let p = sc.photo_for(&s, true);
            slot_json(&sc, &st2, &s, p.as_ref())
        });
        let next = sc.next_slot(t).map(|s| {
            let p = sc.photo_for(&s, true);
            slot_json(&sc, &st2, &s, p.as_ref())
        });
        let devices = st2.db.devices();
        let household = st2.db.settings().display.mount;
        let panel_json = |d: &crate::db::Device| {
            let tel: Option<(Option<f64>, Option<i64>, i64)> = st2
                .db
                .conn()
                .query_row(
                    "SELECT battery_pct, charging, at FROM telemetry WHERE device_id=? ORDER BY at DESC LIMIT 1",
                    [&d.device_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .ok();
            let small = crate::panels::small(d.kind.as_deref());
            let cfg = crate::pages::config(&st.db, &d.device_id);
            json!({
                "device": d,
                "battery": tel.and_then(|t| t.0), "charging": tel.and_then(|t| t.1).map(|c| c != 0),
                "reported_at": tel.map(|t| t.2),
                "missed_wake": d.missed_wake(t),
                "mount": d.hangs(&household),
                "model": crate::panels::small(d.kind.as_deref()).map(|s| s.name),
                "own_pages": small.is_some() && cfg.own(),
                // what a panel that follows the frame shows: "photo", "strip" (photo and tiles) or "board"
                "mirror_shows": match (cfg.mirror.kind.as_str(), cfg.mirror.tiles.is_empty()) { ("board", _) => "board", (_, true) => "photo", _ => "strip" },
            })
        };
        // "panel" is the frame the pages talk about: the large one where there is one (the
        // first, when there are several). A small panel shows the same slots; "panels" lists them all.
        let approved: Vec<_> = devices.iter().filter(|d| d.approved).collect();
        let first = st2.db.main_frame().map(|m| m.device_id);
        let main = approved.iter().copied().find(|d| Some(&d.device_id) == first.as_ref());
        let main = main.or_else(|| approved.iter().copied().max_by_key(|d| d.last_seen.unwrap_or(0)));
        let panel = main.map(panel_json);
        let panels: Vec<Value> = approved.iter().copied().map(panel_json).collect();
        // waiting to be connected, or (a small panel) to be connected again
        let pending: Vec<_> = devices.iter().filter(|d| (!d.approved && d.last_seen.unwrap_or(0) > t - 2 * 86400) || d.asks_again.is_some_and(|a| a > t - 2 * 86400)).collect();
        let count = |w: &str| -> i64 {
            st2.db.conn().query_row(&format!("SELECT COUNT(*) FROM photos WHERE {w}"), [], |r| r.get(0)).unwrap_or(0)
        };
        let pkg = library::package(&st2.paths);
        let port = st2.port;
        // a recipe that is on: where, and which of these displays asked since (`recipes.rs`)
        let recipe = crate::recipes::showing(&st2.db, t).map(|(s, r)| {
            let on: Vec<_> = approved.iter().filter(|d| crate::recipes::on(&st2.db, &d.device_id, t).is_some()).collect();
            json!({
                "id": r.id, "title": r.title, "since": s.since, "until": s.until,
                "panels": on.iter().map(|d| json!({ "id": d.device_id, "name": d.name, "shown": d.last_seen.unwrap_or(0) >= s.since })).collect::<Vec<_>>(),
            })
        });
        let trips = sources::trip_views_in(&st2.db, &sc.s, sc.date_of(t), crate::i18n::lang());
        json!({
            "now": t,
            // which web app this server has: a page loaded before an update notices and reloads
            "web": web_build(),
            "current": cur, "next": next,
            "panel": panel, "panels": panels, "pending": pending,
            "panel_installer": crate::firmware::installer_published().then(crate::firmware::installer_url),
            "photos": { "pool": count("enabled=1 AND deleted_at IS NULL"), "all": count("deleted_at IS NULL"), "trash": count("deleted_at IS NOT NULL") },
            "paused": sc.s.schedule.paused,
            "portrait": sc.s.display.portrait(),
            "test_pattern": sc.s.display.test_pattern,
            "battery_estimate": battery_estimate(&sc.s),
            "package": pkg.map(|p| json!({"version": p.version, "package_id": p.package_id, "size": p.size})),
            "server_url": server_url(port),
            "trips": trips,
            "recipe": recipe,
        })
    })
    .await?;
    Ok(Json(v).into_response())
}

#[derive(Deserialize)]
pub struct DaysQ {
    days: Option<i64>,
}

pub async fn programme(State(st): State<Shared>, Query(q): Query<DaysQ>) -> R {
    let days = q.days.unwrap_or(7).clamp(1, 31);
    let st2 = st.clone();
    let v = blocking(move || programme_json(&st2, days)).await?;
    Ok(Json(v).into_response())
}

/// The coming slots by day, each with its picture.
pub(crate) fn programme_json(st: &Shared, days: i64) -> Value {
    let sc = Sched::new(&st.db);
    let mut out: Vec<Value> = vec![];
    for (slot, p) in sc.programme(days) {
        let sj = slot_json(&sc, st, &slot, p.as_ref());
        if out.last().is_none_or(|d| d["date"] != json!(slot.date)) {
            let d = NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d").unwrap();
            let info = sc.day_info(d);
            out.push(json!({ "date": slot.date, "day": day_label(&sc, &slot.date), "kind": info.kind, "label": info.label, "slots": [] }));
        }
        out.last_mut().unwrap()["slots"].as_array_mut().unwrap().push(sj);
    }
    json!({ "days": out, "paused": sc.s.schedule.paused })
}

#[derive(Deserialize, Default)]
pub struct PinBody {
    photo_id: Option<i64>,
}

pub async fn slot_action(State(st): State<Shared>, Path((key, action)): Path<(String, String)>, body: Option<Json<PinBody>>) -> R {
    let st2 = st.clone();
    let body = body.map(|b| b.0).unwrap_or_default();
    blocking(move || slot_do(&st2, &key, &action, body.photo_id)).await??;
    Ok(Json(json!({"ok": true})).into_response())
}

/// Another picture for a coming slot (`reroll`), a fixed one (`pin`), or the choice set free (`unpin`).
pub(crate) fn slot_do(st: &Shared, key: &str, action: &str, photo_id: Option<i64>) -> Result<(), ApiError> {
    let sc = Sched::new(&st.db);
    let slot = sc.slot_by_key(key).ok_or_else(not_found)?;
    if st.db.slot(key).is_some_and(|r| r.served_at.is_some()) {
        return Err(bad(&tr!("This picture is already on the frame.", "Dieses Bild hängt schon am Rahmen.")));
    }
    match action {
        "reroll" => {
            sc.reroll(&slot);
        }
        "pin" => {
            let id = photo_id.or_else(|| sc.photo_for(&slot, true).map(|p| p.id)).ok_or_else(|| bad(&tr!("no picture", "kein Bild")))?;
            st.db.photo(id).filter(|p| p.deleted_at.is_none()).ok_or_else(not_found)?;
            sc.pin(&slot, id);
        }
        "unpin" => sc.unpin(&slot),
        _ => return Err(not_found()),
    }
    prepare_later(st, &slot.key);
    Ok(())
}

/// Slots whose frame picture is to be prepared, in order and each once, and whether a worker
/// is at it. Someone browsing with ↻ changes a slot faster than a Pi draws it (12-17 s): the
/// slot then waits once, behind the one picture being drawn, and is drawn with the photo it has
/// when its turn comes. So a frame asking for its picture waits behind one render at most.
#[derive(Default)]
pub(crate) struct Prepare {
    keys: std::collections::VecDeque<String>,
    running: bool,
}

impl Prepare {
    pub(crate) const fn new() -> Self {
        Prepare { keys: std::collections::VecDeque::new(), running: false }
    }

    /// Adds a slot unless it waits already; true if a worker has to be started.
    pub(crate) fn add(&mut self, key: &str) -> bool {
        if !self.keys.iter().any(|k| k == key) {
            self.keys.push_back(key.to_string());
        }
        !std::mem::replace(&mut self.running, true)
    }

    /// The next slot for the worker; None ends it.
    pub(crate) fn next(&mut self) -> Option<String> {
        let k = self.keys.pop_front();
        self.running = k.is_some();
        k
    }
}

static PREPARE: std::sync::Mutex<Prepare> = std::sync::Mutex::new(Prepare::new());

/// Prepares a slot's frame picture later, on a thread of its own. Nobody waiting for an answer
/// needs it: the pages show the photo's thumbnail, the picture is prepared again before the
/// frame wakes (`prepare_ahead`) and made when it asks, if it is still missing then.
fn prepare_later(st: &Shared, key: &str) {
    let start = PREPARE.lock().unwrap_or_else(|e| e.into_inner()).add(key);
    // not in tests: nothing that outlives the test's folder (they call `prepare_queued`)
    #[cfg(not(test))]
    if start {
        let st2 = st.clone();
        std::thread::spawn(move || prepare_queued(&st2, &PREPARE));
    }
    #[cfg(test)]
    let _ = (st, start);
}

/// Works through the queue, each slot with the photo it has now: a choice replaced while it
/// waited is never drawn.
pub(crate) fn prepare_queued(st: &Shared, queue: &std::sync::Mutex<Prepare>) {
    loop {
        let Some(key) = queue.lock().unwrap_or_else(|e| e.into_inner()).next() else { return };
        let sc = Sched::new(&st.db);
        let Some(slot) = sc.slot_by_key(&key) else { continue };
        if let Some(p) = sc.photo_for(&slot, true) {
            if let Err(e) = sc.ensure_slot_render(&st.paths, &slot, &p) {
                let id = p.id;
                st.db.event("error", &trh!("Picture {id} could not be prepared: {e}", "Bild {id} ließ sich nicht vorbereiten: {e}"), None);
            }
        }
    }
}

#[derive(Deserialize)]
pub struct PhotosQ {
    view: Option<String>,
}

pub async fn photos(State(st): State<Shared>, Query(q): Query<PhotosQ>) -> R {
    let w = match q.view.as_deref().unwrap_or("all") {
        "favorites" => "favorite=1 AND deleted_at IS NULL",
        "off" => "enabled=0 AND deleted_at IS NULL",
        "trash" => "deleted_at IS NOT NULL",
        "unreviewed" => "reviewed=0 AND deleted_at IS NULL",
        _ => "deleted_at IS NULL",
    };
    let list: Vec<Value> = st.db.photos(w).iter().map(photo_json).collect();
    Ok(Json(json!({ "photos": list })).into_response())
}

pub async fn photo(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    let p = st.db.photo(id).ok_or_else(not_found)?;
    let s = st.db.settings();
    let mut v = photo_json(&p);
    // what "auto" means for this photo in each orientation
    for (name, portrait) in [("portrait", true), ("landscape", false)] {
        let mut d = s.display.clone();
        d.mount = if portrait { "portrait_ccw".into() } else { "landscape".into() };
        let (tw, th) = d.logical_size();
        let fit = render::effective_fit(p.fit_for(portrait), p.crop_for(portrait), p.width as u32, p.height as u32, &d);
        let crop = render::fix_aspect(
            p.crop_for(portrait).unwrap_or_else(|| render::centre_crop(p.width as u32, p.height as u32, tw, th)),
            p.width as u32,
            p.height as u32,
            tw,
            th,
        );
        v[format!("auto_{name}")] = json!({ "fit": fit, "crop": crop, "aspect": tw as f32 / th as f32 });
    }
    Ok(Json(v).into_response())
}

pub async fn upload(State(st): State<Shared>, who: Option<axum::Extension<crate::auth::Who>>, actor: Option<axum::Extension<crate::tokens::Actor>>, mut mp: Multipart) -> R {
    let token = actor.and_then(|a| match a.0 {
        crate::tokens::Actor::Token(t) => Some(t),
        crate::tokens::Actor::Person => None,
    });
    let Some(t) = token else {
        let (added, existing, errors, _) = receive(&st, &mut mp, Intake::person(who.map(|w| w.0 .0))).await?;
        return Ok(Json(json!({ "added": added, "existing": existing, "errors": errors })).into_response());
    };
    // a token: its name is the giver, whatever the form says ("Kim's iPhone" for the Shortcut)
    let key = t.scope == crate::tokens::Scope::Upload;
    if key && free_bytes(&st.paths.originals).is_some_and(|f| f < MIN_FREE) {
        return Err(ApiError(StatusCode::INSUFFICIENT_STORAGE, "the server's disk is nearly full".into()));
    }
    let intake = Intake { by: Some(t.name.clone()), form_by: false, restore: !key, max_files: if key { 1 } else { usize::MAX } };
    let (added, existing, errors, _) = receive(&st, &mut mp, intake).await?;
    if key {
        // an upload key learns how it went, not which pictures the library holds
        return Ok(Json(json!({ "added": added.len(), "existing": existing.len(), "errors": errors })).into_response());
    }
    Ok(Json(json!({ "added": added, "existing": existing, "errors": errors })).into_response())
}

/// Free space an upload key leaves on the disk at least.
const MIN_FREE: u64 = 500 * 1024 * 1024;

/// Bytes free on the disk holding `path` (Unix; elsewhere unknown).
#[cfg(unix)]
fn free_bytes(path: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `s` a writable statvfs
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_bytes(_: &std::path::Path) -> Option<u64> {
    None
}

/// How pictures from one request are taken in.
struct Intake {
    /// The giver noted with them.
    by: Option<String>,
    /// Whether a `by` field in the form may name another.
    form_by: bool,
    /// Whether a picture in the trash comes back when it is sent again.
    restore: bool,
    /// Pictures taken from one request.
    max_files: usize,
}

impl Intake {
    /// A person signed in: the form's `by`, else the passkey's name.
    fn person(who: Option<String>) -> Intake {
        Intake { by: who, form_by: true, restore: true, max_files: usize::MAX }
    }
}

/// Reads every file from a multipart form and adds it. Returns (ids added, ids already there,
/// error messages, texts sent along: a page shared from another app).
/// The passkey's name stands in when the form names nobody, as with Android sharing.
async fn receive(st: &Shared, mp: &mut Multipart, intake: Intake) -> Result<(Vec<i64>, Vec<i64>, Vec<String>, Vec<String>), ApiError> {
    let mut texts = vec![];
    let mut added = vec![];
    let mut existing = vec![];
    let mut errors = vec![];
    let mut by: Option<String> = intake.by.clone();
    let mut files = 0;
    while let Some(field) = mp.next_field().await.map_err(|e| bad(&e.to_string()))? {
        if field.name() == Some("by") {
            let named = field.text().await.ok().filter(|s| !s.is_empty());
            if intake.form_by {
                by = named;
            }
            continue;
        }
        if field.file_name().is_none() && matches!(field.name(), Some("title" | "text" | "url")) {
            texts.extend(field.text().await.ok().filter(|s| !s.is_empty()));
            continue;
        }
        files += 1;
        if files > intake.max_files {
            errors.push(tr!("one picture per request", "ein Bild je Anfrage"));
            break;
        }
        let name = field.file_name().map(str::to_string).unwrap_or_else(|| tr!("picture", "bild"));
        if field.content_type().is_some_and(|c| !c.starts_with("image/") && c != "application/octet-stream") {
            errors.push(tr!("{name}: not a picture", "{name}: kein Bild"));
            continue;
        }
        let bytes = field.bytes().await.map_err(|e| bad(&e.to_string()))?;
        if bytes.is_empty() {
            continue;
        }
        let st2 = st.clone();
        let by2 = by.clone();
        let (restore, one_at_a_time) = (intake.restore, intake.max_files == 1);
        match blocking(move || {
            // pictures from upload keys are opened one after another: two large ones at once
            // could take a Pi's memory
            static KEYS: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _turn = one_at_a_time.then(|| KEYS.lock().unwrap_or_else(|e| e.into_inner()));
            let giver = if restore { library::Giver::Person } else { library::Giver::Key };
            let r = library::add_bytes_as(&st2.db, &st2.paths, &bytes, &name, "upload", by2.as_deref(), giver);
            if let Ok(Added::New(id)) = &r {
                // suggestions right away, so the review can start as soon as the upload is done
                let _ = st2.db.conn().execute("UPDATE photos SET reviewed=0 WHERE id=?", [*id]);
                if let Err(e) = cutout::suggest(&st2.db, &st2.paths, *id) {
                    tracing::warn!("cutout suggestions for {id}: {e}");
                }
            }
            r
        })
        .await?
        {
            Ok(Added::New(id)) => added.push(id),
            Ok(Added::Existing(id)) => existing.push(id),
            Err(e) => errors.push(e.to_string()),
        }
    }
    if !added.is_empty() {
        // the coming slots were chosen without the new pictures: choose again
        st.db.forget_planned_slots();
    }
    Ok((added, existing, errors, texts))
}

/// Android share target: "Teilen → Bilderrahmen" in Google Fotos posts here.
pub async fn share(State(st): State<Shared>, who: Option<axum::Extension<crate::auth::Who>>, mut mp: Multipart) -> Result<Redirect, ApiError> {
    let (added, existing, errors, texts) = receive(&st, &mut mp, Intake::person(who.map(|w| w.0 .0))).await?;
    // a recipe shared from the browser or the site's app: its link waits on the recipes page,
    // where a tap fetches it. A link to any other site goes there too: the page says which
    // sites work and offers to enter the recipe by hand.
    if added.is_empty() && existing.is_empty() && errors.is_empty() {
        let text = texts.join(" ");
        if let Some(link) = crate::recipe_import::address(&text).ok().or_else(|| crate::recipe_import::link(&text).map(str::to_string)) {
            let link: String = link.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
            return Ok(Redirect::to(&format!("/#/rezepte?link={link}")));
        }
    }
    if !added.is_empty() {
        // straight to the cutout suggestions for the new pictures
        let ids: Vec<String> = added.iter().map(|i| i.to_string()).collect();
        return Ok(Redirect::to(&format!("/#/ausschnitte?ids={}", ids.join(","))));
    }
    Ok(Redirect::to(&format!("/#/bilder?added={}&existing={}&errors={}", added.len(), existing.len(), errors.len())))
}

#[derive(Deserialize)]
pub struct PhotoPatch {
    enabled: Option<bool>,
    favorite: Option<bool>,
    #[serde(default, with = "double_option")]
    crop_portrait: Option<Option<Crop>>,
    #[serde(default, with = "double_option")]
    crop_landscape: Option<Option<Crop>>,
    fit_portrait: Option<String>,
    fit_landscape: Option<String>,
    /// Degrees clockwise; crops given along with it are in the turned picture.
    tilt: Option<f32>,
}

mod double_option {
    use serde::{Deserialize, Deserializer};
    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Ok(Some(Option::deserialize(d)?))
    }
}

pub async fn photo_patch(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<PhotoPatch>) -> R {
    let p = st.db.photo(id).ok_or_else(not_found)?;
    if let Some(t) = b.tilt.map(|t| (t * 100.0).round() / 100.0).filter(|t| *t != p.tilt) {
        if p.webcam.is_some() || !(-crate::straighten::MAX..=crate::straighten::MAX).contains(&t) {
            return Err(bad("tilt"));
        }
        crate::straighten::set(&st.db, &st.paths, &p, t)?;
    }
    {
        let c = st.db.conn();
        if let Some(v) = b.enabled {
            c.execute("UPDATE photos SET enabled=? WHERE id=?", params![v as i64, id])?;
        }
        if let Some(v) = b.favorite {
            c.execute("UPDATE photos SET favorite=? WHERE id=?", params![v as i64, id])?;
        }
        let mut changed = false;
        for (col, v) in [("crop_portrait", &b.crop_portrait), ("crop_landscape", &b.crop_landscape)] {
            if let Some(v) = v {
                let s = v.map(|c| serde_json::to_string(&c).unwrap());
                c.execute(&format!("UPDATE photos SET {col}=? WHERE id=?"), params![s, id])?;
                changed = true;
            }
        }
        for (col, v) in [("fit_portrait", &b.fit_portrait), ("fit_landscape", &b.fit_landscape)] {
            if let Some(v) = v {
                if !["auto", "crop", "whole"].contains(&v.as_str()) {
                    return Err(bad("fit"));
                }
                c.execute(&format!("UPDATE photos SET {col}=? WHERE id=?"), params![v, id])?;
                changed = true;
            }
        }
        if changed {
            c.execute("UPDATE photos SET rev=rev+1 WHERE id=?", [id])?;
        }
    }
    if b.enabled.is_some_and(|v| v != p.enabled) {
        // the pool changed (also for webcams that only come up while there are no photos)
        st.db.forget_planned_slots();
    }
    photo(State(st), Path(id)).await
}

#[derive(Deserialize)]
pub struct WebcamIn {
    name: Option<String>,
    url: Option<String>,
    when: Option<String>,
}

/// Adds a webcam: a still-image address the household chose (issue #8).
pub async fn webcam_add(State(st): State<Shared>, who: Option<axum::Extension<crate::auth::Who>>, Json(b): Json<WebcamIn>) -> R {
    let url = b.url.filter(|u| !u.trim().is_empty()).ok_or_else(|| bad(&tr!("Please give the webcam's address.", "Bitte die Adresse der Webcam angeben.")))?;
    let by = who.map(|w| w.0 .0);
    let st2 = st.clone();
    let id = blocking(move || {
        crate::webcam::add(&st2.db, &st2.paths, b.name.as_deref().unwrap_or(""), &url, b.when.as_deref().unwrap_or("empty"), by.as_deref())
    })
    .await?
    .map_err(|e| bad(&e.to_string()))?;
    // the coming slots were chosen without it: choose again
    st.db.forget_planned_slots();
    photo(State(st), Path(id)).await
}

pub async fn webcam_patch(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<WebcamIn>) -> R {
    let old = st.db.photo(id).and_then(|p| p.webcam).ok_or_else(not_found)?;
    let rule_changed = b.when.as_deref().is_some_and(|w| w != old.when);
    let st2 = st.clone();
    blocking(move || crate::webcam::edit(&st2.db, &st2.paths, id, b.name.as_deref(), b.url.as_deref(), b.when.as_deref()))
        .await?
        .map_err(|e| bad(&e.to_string()))?;
    if rule_changed {
        st.db.forget_planned_slots();
    }
    photo(State(st), Path(id)).await
}

/// Fetches the webcam's picture now (to look at it in the web app).
pub async fn webcam_refresh(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    let p = st.db.photo(id).filter(|p| p.webcam.is_some()).ok_or_else(not_found)?;
    let st2 = st.clone();
    blocking(move || crate::webcam::refresh(&st2.db, &st2.paths, &p)).await?.map_err(|e| bad(&e.to_string()))?;
    photo(State(st), Path(id)).await
}

pub async fn photo_delete(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    st.db.conn().execute("UPDATE photos SET deleted_at=? WHERE id=?", params![now(), id])?;
    Ok(Json(json!({"ok": true})).into_response())
}

pub async fn photo_restore(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    st.db.conn().execute("UPDATE photos SET deleted_at=NULL WHERE id=?", [id])?;
    Ok(Json(json!({"ok": true})).into_response())
}

/// "Als Nächstes zeigen": pins the photo into the next slot.
pub async fn photo_next(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    let st2 = st.clone();
    let v = blocking(move || show_next(&st2, id)).await??;
    Ok(Json(v).into_response())
}

pub(crate) fn show_next(st: &Shared, id: i64) -> Result<Value, ApiError> {
    let sc = Sched::new(&st.db);
    st.db.photo(id).filter(|p| p.deleted_at.is_none()).ok_or_else(not_found)?;
    let slot = sc.next_slot(now()).ok_or_else(|| bad(&tr!("no next slot", "kein nächster Termin")))?;
    sc.pin(&slot, id);
    let v = json!({ "slot": slot.key, "day": day_label(&sc, &slot.date), "time": slot.time });
    prepare_later(st, &slot.key);
    Ok(v)
}

pub async fn thumb(State(st): State<Shared>, Path(id): Path<i64>) -> Response {
    let path = st.paths.thumb(id);
    if !path.exists() {
        if let Some(p) = st.db.photo(id) {
            let st2 = st.clone();
            let _ = blocking(move || render::thumbnail(&st2.paths.picture(&p), 480).map(|b| std::fs::write(st2.paths.thumb(p.id), b))).await;
        }
    }
    match std::fs::read(&path) {
        Ok(b) => ([("content-type", "image/jpeg"), ("cache-control", "max-age=86400")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
pub struct ImageQ {
    /// Not straightened: the editor turns it itself.
    #[serde(default)]
    raw: u8,
}

/// The photo for the crop editor: upright, at most 1600 px.
pub async fn photo_image(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<ImageQ>) -> Response {
    let Some(mut p) = st.db.photo(id) else { return StatusCode::NOT_FOUND.into_response() };
    let raw = q.raw == 1 && p.tilt != 0.0;
    if raw {
        p.tilt = 0.0;
    }
    let path = st.paths.thumbs.join(format!("{id}.{}.jpg", if raw { "raw" } else { "edit" }));
    if !path.exists() {
        let st2 = st.clone();
        let path2 = path.clone();
        let _ = blocking(move || render::thumbnail(&st2.paths.picture(&p), 1600).map(|b| std::fs::write(path2, b))).await;
    }
    match std::fs::read(&path) {
        Ok(b) => ([("content-type", "image/jpeg"), ("cache-control", "max-age=86400")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The angle that would level the photo's horizon, if one is found.
pub async fn photo_tilt(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    let p = st.db.photo(id).ok_or_else(not_found)?;
    let st2 = st.clone();
    let tilt = if p.webcam.is_some() { None } else { blocking(move || render::open_photo(&st2.paths.original(&p)).map(|i| crate::straighten::suggest(&i))).await?? };
    Ok(Json(json!({ "suggestion": tilt.map(|t| (t as f64 * 10.0).round() / 10.0) })).into_response())
}

#[derive(Deserialize)]
pub struct PreviewQ {
    orientation: Option<String>,
}

/// How the photo will look on the panel (dithered, in the measured ink colours).
pub async fn photo_preview(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<PreviewQ>) -> Response {
    let st2 = st.clone();
    let res = blocking(move || -> anyhow::Result<Vec<u8>> {
        let sc = Sched::new(&st2.db);
        let p = st2.db.photo(id).ok_or_else(|| anyhow::anyhow!("not found"))?;
        let want_portrait = match q.orientation.as_deref() {
            Some("portrait") => true,
            Some("landscape") => false,
            _ => sc.s.display.portrait(),
        };
        if want_portrait == sc.s.display.portrait() {
            let key = sc.ensure_render(&st2.paths, &p)?;
            return Ok(std::fs::read(st2.paths.renders.join(format!("{key}.sim.jpg")))?);
        }
        let mut d = sc.s.display.clone();
        d.mount = if want_portrait { "portrait_ccw".into() } else { "landscape".into() };
        Ok(render::render_photo(&st2.paths.picture(&p), p.crop_for(want_portrait), p.fit_for(want_portrait), &d, &sc.s.tone)?.sim_jpeg)
    })
    .await;
    match res {
        Ok(Ok(b)) => ([("content-type", "image/jpeg"), ("cache-control", "no-store")], b).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn test_pattern_preview(State(st): State<Shared>) -> Response {
    let st2 = st.clone();
    let res = blocking(move || -> anyhow::Result<Vec<u8>> {
        let sc = Sched::new(&st2.db);
        let key = sc.ensure_test_pattern(&st2.paths)?;
        Ok(std::fs::read(st2.paths.renders.join(format!("{key}.sim.jpg")))?)
    })
    .await;
    match res {
        Ok(Ok(b)) => ([("content-type", "image/jpeg"), ("cache-control", "no-store")], b).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

// -- settings ----------------------------------------------------------------

pub async fn settings_get(State(st): State<Shared>) -> R {
    let s = st.db.settings();
    let mounts: Vec<Value> = mounts().iter().map(|(k, v)| json!({"id": k, "label": v})).collect();
    // passwords never leave the server
    let mut shown = Settings { info: s.info.masked(), ..s.clone() };
    sources::registry::mask(&mut shown);
    // how the main frame hangs: its own setting where it has one
    let frame_mount = st.db.main_frame().map_or_else(|| s.display.mount.clone(), |d| d.hangs(&s.display.mount));
    let source_defs = sources::registry::described(&s, crate::i18n::lang());
    Ok(Json(json!({ "settings": shown, "mounts": mounts, "frame_mount": frame_mount, "battery_estimate": battery_estimate(&s), "source_defs": source_defs })).into_response())
}

pub async fn settings_put(State(st): State<Shared>, Json(s): Json<Settings>) -> R {
    let st2 = st.clone();
    blocking(move || save_settings(&st2, s)).await??;
    settings_get(State(st)).await
}

/// Tiles the large frame's column may list; more would not fit anyway.
const MAX_COLUMN: usize = 12;

/// A key the column can show: its own four, a source's tile (`rahmen.github`), or a tile
/// someone may still deliver; never another of the server's own (`rahmen.today` is the
/// calendar's business).
fn column_key(k: &str) -> bool {
    match k.strip_prefix(crate::tiles::BUILT_IN) {
        _ if crate::info::ColTile::own(k) => true,
        Some(rest) => sources::registry::ALL.iter().any(|d| rest == d.id || rest.starts_with(&format!("{}.", d.id))),
        None => crate::tiles::valid_key(k),
    }
}

/// Checks and stores the settings and starts what follows from the change. Runs on a blocking
/// thread: names of schools and calendars may need the network.
pub(crate) fn save_settings(st: &Shared, mut s: Settings) -> Result<(), ApiError> {
    if let Err(lost) = s.to_text() {
        let lost = lost.join(", ");
        return Err(bad(&tr!("Not a usable value: {lost}", "Kein brauchbarer Wert: {lost}")));
    }
    // an older page may still send the old form ("BY" for the region)
    s.migrate();
    let stored = st.db.settings();
    let known = stored.info.clone();
    // first the stored shape (a pasted address → server and login name), then the passwords:
    // they only come back for the server they are stored for
    s.info.untis.kids.iter_mut().for_each(sources::untis::tidy);
    s.info.unmask(&known);
    s.info.take_calendar_links(&known).map_err(|e| bad(&e))?;
    sources::registry::unmask(&mut s, &stored);
    sources::registry::tidy(&mut s).map_err(|e| bad(&e))?;
    // the large frame's column (#68): known shapes of keys, each once, not more than a column holds
    let col = &mut s.display.column;
    col.iter_mut().for_each(|c| c.key = c.key.trim().to_string());
    let mut seen = std::collections::HashSet::new();
    if let Some(c) = col.iter().find(|c| !column_key(&c.key) || !seen.insert(c.key.clone())) {
        let k = &c.key;
        return Err(bad(&tr!("Column: “{k}” is not a tile that can show there, or there twice.", "Spalte: „{k}“ ist keine Kachel, die dort stehen kann, oder doppelt.")));
    }
    if col.len() > MAX_COLUMN {
        return Err(bad(&tr!("Column: at most {MAX_COLUMN} tiles.", "Spalte: höchstens {MAX_COLUMN} Kacheln.")));
    }
    if s.info.untis.kids.iter().any(|k| k.configured() && k.name.trim().is_empty()) {
        return Err(bad(&tr!("Every child needs a name.", "Jedes Kind braucht einen Namen.")));
    }
    // server and login name of the school from whatever was typed (needs the network at times)
    // a login that is stored as it stands was resolved when it was saved
    let kids = s.info.untis.kids.clone();
    let resolved = kids
        .into_iter()
        .map(|k| if k.configured() && !known.untis.kids.contains(&k) { sources::untis::resolve(&k).map_err(|e| format!("{}: {e}", k.name)) } else { Ok(k) })
        .collect::<Result<Vec<_>, String>>();
    s.info.untis.kids = resolved.map_err(|e| bad(&e))?;
    // a calendar without a name gets the feed's own, or a number
    let cals = s.info.calendars.clone();
    s.info.calendars = cals
        .into_iter()
        .filter(|c| !c.url.trim().is_empty())
        .enumerate()
        .map(|(i, mut c)| {
            c.url = c.url.trim().to_string();
            if c.name.trim().is_empty() {
                c.name = sources::ical::fetch(&c.url).ok().and_then(|ics| sources::ical::calendar_name(&ics)).unwrap_or_else(|| {
                    let n = i + 1;
                    tr!("Calendar {n}", "Kalender {n}")
                });
            }
            c
        })
        .collect::<Vec<_>>();
    // holidays: a date is needed, the end not before the start, in order
    for t in &mut s.info.trips {
        t.name = t.name.trim().to_string();
        if let Some((f, to)) = t.dates() {
            t.to = to.format("%Y-%m-%d").to_string();
            t.from = f.format("%Y-%m-%d").to_string();
        }
        t.ski.retain(|r| !r.url.trim().is_empty());
    }
    if s.info.trips.iter().any(|t| t.dates().is_none()) {
        return Err(bad(&tr!("Every holiday needs a start date.", "Jeder Urlaub braucht ein Anfangsdatum.")));
    }
    s.info.trips.sort_by(|a, b| a.from.cmp(&b.from));
    if s.schedule.timezone.parse::<chrono_tz::Tz>().is_err() {
        return Err(bad(&tr!("unknown time zone", "unbekannte Zeitzone")));
    }
    if !MOUNTS.contains(&s.display.mount.as_str()) {
        return Err(bad(&tr!("unknown orientation", "unbekannte Ausrichtung")));
    }
    if s.schedule.weekday.is_empty() && s.schedule.weekend.is_empty() {
        return Err(bad(&tr!("At least one time, please.", "Mindestens eine Uhrzeit, bitte.")));
    }
    // slots closer together than early_minutes would melt into one
    let min_gap = s.schedule.early_minutes.max(0) + 1;
    for plan in [&s.schedule.weekday, &s.schedule.weekend] {
        let mut mins: Vec<i64> = plan
            .iter()
            .filter_map(|sl| chrono::NaiveTime::parse_from_str(&sl.time, "%H:%M").ok())
            .map(|t| chrono::Timelike::num_seconds_from_midnight(&t) as i64 / 60)
            .collect();
        mins.sort_unstable();
        if mins.windows(2).any(|w| w[1] - w[0] < min_gap) {
            return Err(bad(&tr!("Times must be at least {min_gap} minutes apart.", "Uhrzeiten müssen mindestens {min_gap} Minuten auseinanderliegen.")));
        }
    }
    let old = st.db.settings();
    st.db.save_settings(&s)?;
    // holidays that run as weekend move slots too
    let weekend_days = |x: &Settings| x.info.trips.iter().filter(|t| t.weekend).map(|t| (t.from.clone(), t.to.clone())).collect::<Vec<_>>();
    let trips_moved = weekend_days(&old) != weekend_days(&s);
    if old.schedule != s.schedule || trips_moved {
        let (o, n) = (&old.schedule, &s.schedule);
        // only when the slot keys themselves change (not paused, not early_minutes)
        let slots_changed = o.weekday != n.weekday
            || o.weekend != n.weekend
            || o.holidays_as_weekend != n.holidays_as_weekend
            || o.state != n.state
            || o.country != n.country
            || trips_moved
            || o.timezone != n.timezone;
        if slots_changed {
            // drop chosen-but-not-pinned future slots: their times may not exist any more
            st.db.forget_planned_slots();
        }
        st.db.event("info", &trh!("Schedule changed", "Zeitplan geändert"), None);
    }
    if old.display != s.display || old.tone != s.tone {
        st.db.event("info", &trh!("Display changed, pictures are being prepared again", "Darstellung geändert, Bilder werden neu vorbereitet"), None);
    }
    let holidays_moved = old.schedule.country != s.schedule.country || old.schedule.state != s.schedule.state;
    if old.info != s.info || holidays_moved {
        if old.info.weather != s.info.weather {
            // another place or model: the cached forecast is for the old one
            st.db.cache_retain(sources::WEATHER, &[]);
        }
        // new sources have no cache yet: fetch them now, in the background (not in tests: no
        // network, and nothing that outlives the test's folder)
        #[cfg(not(test))]
        {
            let st2 = st.clone();
            std::thread::spawn(move || {
                let sc = Sched::new(&st2.db);
                sources::refresh(&st2.db, &sc.s, sc.tz, false);
                sc.prepare_ahead(&st2.paths);
            });
        }
    }
    Ok(())
}

// -- information sources -------------------------------------------------------

fn info_status_json(st: &Shared) -> Value {
    let sc = Sched::new(&st.db);
    json!({ "configured": sc.s.info.any_configured(), "sources": sources::status(&st.db, &sc.s, sc.tz) })
}

pub async fn info_status(State(st): State<Shared>) -> R {
    let st2 = st.clone();
    Ok(Json(blocking(move || info_status_json(&st2)).await?).into_response())
}

/// Fetches everything now, whether due or not.
pub async fn info_refresh(State(st): State<Shared>) -> R {
    let st2 = st.clone();
    let v = blocking(move || {
        let sc = Sched::new(&st2.db);
        sources::refresh(&st2.db, &sc.s, sc.tz, true);
        sc.prepare_ahead(&st2.paths);
        info_status_json(&st2)
    })
    .await?;
    Ok(Json(v).into_response())
}

#[derive(Deserialize)]
pub struct NameBody {
    pub name: String,
}

pub async fn info_geocode(Json(b): Json<NameBody>) -> R {
    if b.name.trim().len() < 2 {
        return Err(bad(&tr!("A place name, please.", "Ortsname, bitte.")));
    }
    let places = blocking(move || sources::weather::geocode(&b.name)).await??;
    Ok(Json(json!({ "places": places })).into_response())
}

/// WebUntis school search: name → server and login name for the kid card.
pub async fn info_untis_schools(Json(b): Json<NameBody>) -> R {
    if b.name.trim().len() < 3 {
        return Err(bad(&tr!("At least three characters, please.", "Mindestens drei Zeichen, bitte.")));
    }
    let r = blocking(move || sources::untis::search_schools(&b.name)).await?;
    match r {
        Ok(schools) => Ok(Json(json!({ "schools": schools })).into_response()),
        // the search itself is down: no error, the page shows the way around it under the box
        Err(e) if e.downcast_ref::<sources::untis::SearchDown>().is_some() => Ok(Json(json!({ "schools": [], "down": e.to_string() })).into_response()),
        Err(e) => Err(bad(&e.to_string())),
    }
}

#[derive(Deserialize)]
pub struct UntisTestBody {
    pub kid: crate::settings::UntisKid,
}

#[derive(Deserialize)]
pub struct UrlBody {
    pub url: String,
    /// With a masked `url`: which stored calendar (`Calendar::key`).
    #[serde(default)]
    pub key: String,
}

/// Fetches a calendar feed with the address from the form and says what it holds.
pub async fn info_calendar_test(State(st): State<Shared>, Json(b): Json<UrlBody>) -> R {
    let st2 = st.clone();
    let r = blocking(move || {
        let sc = Sched::new(&st2.db);
        // the mask stands for the stored link it was shown for, never for another
        let sent = crate::settings::Calendar { url: b.url.clone(), key: b.key.clone(), ..Default::default() };
        let url = match sent.stored_link(&sc.s.info.calendars) {
            // a page from before the masks, or one older than the calendars
            Some(_) if b.key.is_empty() => return Err(anyhow::anyhow!(tr!("Reload the page, then test again.", "Bitte die Seite neu laden, dann noch einmal testen."))),
            Some(u) if u.is_empty() => {
                return Err(anyhow::anyhow!(tr!(
                    "This calendar was changed elsewhere. Reload the page.",
                    "Dieser Kalender wurde anderswo geändert. Bitte die Seite neu laden."
                )))
            }
            Some(u) => u,
            None => b.url.trim().to_string(),
        };
        // a link pasted in full that is stored already: the page cannot see it behind the masks
        let stored = !b.url.trim().is_empty() && sc.s.info.calendars.iter().any(|c| sources::ical::address(&c.url) == sources::ical::address(&b.url));
        sources::calendar_test(&url, sc.tz).map(|msg| (msg, stored))
    })
    .await?;
    match r {
        Ok((msg, stored)) => Ok(Json(json!({ "ok": true, "message": msg, "stored": stored })).into_response()),
        Err(e) => Ok(Json(json!({ "ok": false, "message": e.to_string() })).into_response()),
    }
}

/// Tries a child's login with what the form holds (the mask stands for the stored password).
pub async fn info_untis_test(State(st): State<Shared>, Json(b): Json<UntisTestBody>) -> R {
    let st2 = st.clone();
    let r = blocking(move || {
        let sc = Sched::new(&st2.db);
        let mut kid = b.kid;
        sources::untis::tidy(&mut kid);
        if kid.password == crate::settings::PASSWORD_MASK {
            // only towards the server it is stored for: never to one a caller names
            kid.password = sc
                .s
                .info
                .untis
                .kids
                .iter()
                .find(|o| o.user == kid.user.trim() && o.school == kid.school.trim() && o.server.trim().eq_ignore_ascii_case(kid.server.trim()))
                .map(|o| o.password.clone())
                .unwrap_or_default();
        }
        let today = sc.date_of(now());
        sources::untis::test(&kid, today)
    })
    .await?;
    match r {
        Ok(msg) => Ok(Json(json!({ "ok": true, "message": msg })).into_response()),
        Err(e) => Ok(Json(json!({ "ok": false, "message": e.to_string() })).into_response()),
    }
}

// -- occasions -----------------------------------------------------------------

pub async fn occasions(State(st): State<Shared>) -> R {
    let list: Vec<Value> = st
        .db
        .occasions()
        .into_iter()
        .map(|o| {
            let p = o.photo_id.and_then(|id| st.db.photo(id));
            let mut v = serde_json::to_value(&o).unwrap();
            v["photo"] = p.as_ref().map(photo_json).unwrap_or(Value::Null);
            v
        })
        .collect();
    Ok(Json(json!({ "occasions": list })).into_response())
}

fn forget_occasion_slots(st: &Shared, o: &Occasion) {
    let md = format!("{:02}-{:02}", o.month, o.day);
    let _ = st.db.conn().execute(
        "DELETE FROM slots WHERE served_at IS NULL AND slot_ts > ? AND (occasion_id=? OR (pinned=0 AND substr(slot_key,6,5)=?))",
        params![now(), o.id, md],
    );
}

pub async fn occasion_save(State(st): State<Shared>, id: Option<Path<i64>>, Json(mut o): Json<Occasion>) -> R {
    if o.name.trim().is_empty() || NaiveDate::from_ymd_opt(o.year.unwrap_or(2024), o.month, o.day).is_none() {
        return Err(bad(&tr!("A name and a valid date, please.", "Name und ein gültiges Datum, bitte.")));
    }
    o.text = o.text.chars().take(80).collect();
    {
        let c = st.db.conn();
        match id {
            Some(Path(id)) => {
                c.execute(
                    "UPDATE occasions SET name=?, month=?, day=?, year=?, photo_id=?, text=?, enabled=? WHERE id=?",
                    params![o.name, o.month, o.day, o.year, o.photo_id, o.text, o.enabled as i64, id],
                )?;
                o.id = id;
            }
            None => {
                c.execute(
                    "INSERT INTO occasions(name, month, day, year, photo_id, text, enabled) VALUES(?,?,?,?,?,?,?)",
                    params![o.name, o.month, o.day, o.year, o.photo_id, o.text, o.enabled as i64],
                )?;
                o.id = c.last_insert_rowid();
            }
        }
    }
    forget_occasion_slots(&st, &o);
    occasions(State(st)).await
}

pub async fn occasion_delete(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    if let Some(o) = st.db.occasions().into_iter().find(|o| o.id == id) {
        forget_occasion_slots(&st, &o);
    }
    st.db.conn().execute("DELETE FROM occasions WHERE id=?", [id])?;
    occasions(State(st)).await
}

// -- panels, package, log --------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct PanelBody {
    name: Option<String>,
    mount: Option<String>,
}

/// A short name for the web app as built into this program (it changes with every change to it).
fn web_build() -> &'static str {
    use sha2::{Digest, Sha256};
    static BUILD: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| Sha256::digest(include_str!("../web/app.js")).iter().take(6).map(|b| format!("{b:02x}")).collect());
    &BUILD
}

/// Gets ready what the web app needs to install a new small panel over USB (`installer.rs`).
pub async fn installer(State(st): State<Shared>) -> R {
    let st2 = st.clone();
    match blocking(move || crate::installer::prepare(&st2.paths)).await? {
        Ok(ready) => Ok(Json(ready).into_response()),
        Err(e) => Err(ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}"))),
    }
}

/// The person pressed "Install": the panel that reports next is connected by itself.
pub async fn installer_expect(State(st): State<Shared>) -> R {
    crate::installer::expect(&st.db)?;
    Ok(Json(json!({ "seconds": crate::installer::EXPECT_S })).into_response())
}

/// The person left the page before a panel came.
pub async fn installer_expect_no_more(State(st): State<Shared>) -> R {
    crate::installer::expect_no_more(&st.db)?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// A file of ESP Web Tools. The version is part of the address, so a browser may keep it.
pub async fn installer_tool(State(st): State<Shared>, Path((version, file)): Path<(String, String)>) -> R {
    let bytes = blocking(move || crate::installer::tool(&st.paths, &version, &file)).await?.ok_or_else(not_found)?;
    Ok(([("content-type", "text/javascript; charset=utf-8"), ("cache-control", "private, max-age=86400")], bytes).into_response())
}

/// A board's manifest (`<kind>.json`) or its full image (`<kind>-full.bin`).
pub async fn installer_file(State(st): State<Shared>, Path(file): Path<String>) -> R {
    if let Some(kind) = file.strip_suffix(".json").map(str::to_owned) {
        let manifest = blocking(move || crate::installer::manifest(&st.paths, &kind)).await?.ok_or_else(not_found)?;
        return Ok(([("cache-control", "no-store")], Json(manifest)).into_response());
    }
    let bytes = blocking(move || crate::installer::image(&st.paths, &file)).await?.ok_or_else(not_found)?;
    Ok(([("content-type", "application/octet-stream"), ("cache-control", "no-store")], bytes).into_response())
}

pub async fn panel_action(State(st): State<Shared>, Path((id, action)): Path<(String, String)>, body: Option<Json<PanelBody>>) -> R {
    let d = st.db.device(&id).ok_or_else(not_found)?;
    match action.as_str() {
        "approve" => {
            // connecting again gives a new token; the old one stops working
            st.db.conn().execute(
                "UPDATE devices SET approved=1, token=CASE WHEN asks_again IS NULL THEN token ELSE NULL END, \
                 token_given=CASE WHEN asks_again IS NULL THEN token_given ELSE 0 END, asks_again=NULL WHERE device_id=?",
                [&id],
            )?;
            st.db.event("info", &trh!("Frame {id} approved", "Rahmen {id} freigegeben"), Some(&id));
        }
        // "asks to be connected again", but the panel works: not this panel was asking
        "ignore" => {
            st.db.conn().execute("UPDATE devices SET asks_again=NULL WHERE device_id=?", [&id])?;
        }
        "forget" => {
            st.db.conn().execute("DELETE FROM devices WHERE device_id=?", [&id])?;
            // grants to arrange it go too: a panel that announces the same id later is not
            // the one the household allowed (#54)
            st.db.conn().execute("DELETE FROM token_grants WHERE kind=? AND target=?", params![crate::tokens::PANEL_PAGES, id])?;
            // its battery readings go too: without the device row nobody knows whose they were
            st.db.conn().execute("DELETE FROM telemetry WHERE device_id=?", [&id])?;
            if crate::panels::picture(d.kind.as_deref()).is_some() {
                // its id never comes back: its pages and the answer kept in memory go with it
                st.db.conn().execute("DELETE FROM panel_config WHERE device_id=?", [&id])?;
                st.db.conn().execute("DELETE FROM panel_slots WHERE device_id=?", [&id])?;
                crate::picture::forget(&id);
                st.db.event("info", &trh!("Picture address {id} removed", "Bildadresse {id} entfernt"), Some(&id));
            } else {
                st.db.event("info", &trh!("Frame {id} removed", "Rahmen {id} entfernt"), Some(&id));
            }
        }
        "rename" => {
            let name: String = body.and_then(|b| b.0.name).unwrap_or_default().chars().take(40).collect();
            st.db.conn().execute("UPDATE devices SET name=? WHERE device_id=?", params![name, id])?;
        }
        // how this one hangs; its pictures are made again for it
        "mount" => {
            let mount = body.and_then(|b| b.0.mount).unwrap_or_default();
            set_mount(&st, &id, &mount).map_err(|e| bad(&e))?;
        }
        _ => return Err(not_found()),
    }
    let _ = d;
    Ok(Json(json!({"ok": true})).into_response())
}

/// Stores how a device hangs. The text of the error is for a person.
pub(crate) fn set_mount(st: &Shared, id: &str, mount: &str) -> Result<(), String> {
    if !MOUNTS.contains(&mount) {
        return Err(tr!("unknown orientation", "unbekannte Ausrichtung"));
    }
    let d = st.db.device(id).ok_or_else(|| tr!("unknown device", "unbekanntes Gerät"))?;
    if d.mount.as_deref() == Some(mount) {
        return Ok(());
    }
    st.db.conn().execute("UPDATE devices SET mount=? WHERE device_id=?", params![mount, id]).map_err(|e| e.to_string())?;
    crate::pages::forget_drawn(&st.db, id);
    let (name, how) = (d.name.as_deref().unwrap_or(id), mount_label(mount));
    st.db.event("info", &trh!("{name} now hangs: {how}", "{name} hängt jetzt: {how}"), Some(id));
    Ok(())
}

/// A way of hanging in the household's language, for the log.
fn mount_label(mount: &str) -> String {
    match mount {
        "landscape" => trh!("landscape", "quer"),
        "landscape_flipped" => trh!("landscape, upside down", "quer, auf dem Kopf"),
        "portrait_ccw" => trh!("portrait (rotated left)", "hochkant (nach links gedreht)"),
        "portrait_cw" => trh!("portrait (rotated right)", "hochkant (nach rechts gedreht)"),
        other => other.to_string(),
    }
}

/// A six-digit code for pairing by code (valid 10 minutes).
pub async fn pairing_code(State(st): State<Shared>) -> R {
    let code = format!("{:06}", rand::rng().random_range(0..1_000_000));
    st.db.set_kv("pairing_code", &json!({"code": code, "until": now() + 600}).to_string())?;
    Ok(Json(json!({ "code": code, "valid_s": 600 })).into_response())
}

pub async fn package_upload(State(st): State<Shared>, mut mp: Multipart) -> R {
    while let Some(field) = mp.next_field().await.map_err(|e| bad(&e.to_string()))? {
        let bytes = field.bytes().await.map_err(|e| bad(&e.to_string()))?;
        if bytes.len() < 100 {
            continue;
        }
        let tmp = st.paths.install.join("upload.part");
        std::fs::write(&tmp, &bytes)?;
        // check it before replacing the old one
        let probe = st.paths.data.join("probe");
        let _ = std::fs::remove_dir_all(&probe);
        std::fs::create_dir_all(&probe)?;
        std::fs::rename(&tmp, probe.join("p.wgt"))?;
        let pk = library::package(&crate::library::Paths { install: probe.clone(), ..st.paths.clone() });
        let Some(pk) = pk else {
            let _ = std::fs::remove_dir_all(&probe);
            return Err(bad(&tr!("This is not a Tizen package (.wgt with config.xml).", "Das ist kein Tizen-Paket (.wgt mit config.xml).")));
        };
        for e in std::fs::read_dir(&st.paths.install)?.flatten() {
            if e.path().extension().is_some_and(|x| x == "wgt") {
                let _ = std::fs::remove_file(e.path());
            }
        }
        std::fs::rename(probe.join("p.wgt"), st.paths.install.join(format!("{}.wgt", pk.package_id)))?;
        let _ = std::fs::remove_dir_all(&probe);
        let (id, ver) = (&pk.package_id, &pk.version);
        st.db.event("info", &trh!("Frame app {id} version {ver} provided", "Rahmen-App {id} Version {ver} bereitgestellt"), None);
        return Ok(Json(json!({"version": pk.version, "package_id": pk.package_id})).into_response());
    }
    Err(bad(&tr!("no file", "keine Datei")))
}

pub async fn log(State(st): State<Shared>) -> R {
    Ok(Json(json!({ "events": st.db.events(300) })).into_response())
}

pub async fn battery_history(State(st): State<Shared>) -> R {
    let rows: Vec<(i64, f64)> = {
        let c = st.db.conn();
        // the frame's battery; a small panel's would zigzag through it
        let mut s = c.prepare(&format!(
            "SELECT at, battery_pct FROM telemetry WHERE battery_pct IS NOT NULL AND at > ? \
             AND device_id NOT IN (SELECT device_id FROM devices WHERE kind IN ({})) ORDER BY at",
            crate::panels::kinds_sql()
        ))?;
        let it = s.query_map([now() - 60 * 86400], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.flatten().collect()
    };
    Ok(Json(json!({ "points": rows })).into_response())
}

// -- cutouts (Ausschnitte) --------------------------------------------------------

fn cutouts_json(st: &Shared, id: i64) -> Value {
    let formats: Vec<Value> = cutout::FORMATS.iter().map(|f| json!({ "key": f.key, "label": f.label(), "ratio": f.ratio })).collect();
    // cutouts in formats of earlier versions stay in the database but are not shown
    let cutouts: Vec<cutout::Cutout> = st.db.cutouts(id).into_iter().filter(|c| cutout::format(&c.format).is_some()).collect();
    json!({ "formats": formats, "cutouts": cutouts })
}

pub async fn cutouts(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    st.db.photo(id).ok_or_else(not_found)?;
    Ok(Json(cutouts_json(&st, id)).into_response())
}

pub async fn cutouts_suggest(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    st.db.photo(id).ok_or_else(not_found)?;
    let st2 = st.clone();
    blocking(move || cutout::suggest(&st2.db, &st2.paths, id)).await??;
    Ok(Json(cutouts_json(&st, id)).into_response())
}

#[derive(Deserialize)]
pub struct CutoutNew {
    format: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// A cutout the user drew: stored as chosen.
pub async fn cutout_add(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<CutoutNew>) -> R {
    let p = st.db.photo(id).ok_or_else(not_found)?;
    let fmt = cutout::format(&b.format).ok_or_else(|| bad(&tr!("unknown format", "unbekanntes Format")))?;
    let crop = render::fix_aspect(Crop { x: b.x, y: b.y, w: b.w, h: b.h }, p.width as u32, p.height as u32, (fmt.ratio * 1000.0) as u32, 1000);
    if !(crop.w > 0.05 && crop.h > 0.05) {
        return Err(bad(&tr!("Cutout too small", "Ausschnitt zu klein")));
    }
    st.db.conn().execute(
        "INSERT INTO cutouts(photo_id, format, x, y, w, h, score, suitable, source, chosen, created_at) \
         VALUES(?,?,?,?,?,?,0,1,'user',1,?)",
        params![id, fmt.key, crop.x, crop.y, crop.w, crop.h, now()],
    )?;
    apply_full(&st, &p, fmt.key, Some(crop))?;
    Ok(Json(cutouts_json(&st, id)).into_response())
}

#[derive(Deserialize)]
pub struct CutoutPatch {
    chosen: Option<bool>,
}

pub async fn cutout_patch(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<CutoutPatch>) -> R {
    let c = st.db.cutout(id).ok_or_else(not_found)?;
    let p = st.db.photo(c.photo_id).ok_or_else(not_found)?;
    if let Some(ch) = b.chosen {
        st.db.conn().execute("UPDATE cutouts SET chosen=? WHERE id=?", params![ch as i64, id])?;
        apply_full(&st, &p, &c.format, if ch { Some(c.crop) } else { None })?;
    }
    Ok(Json(cutouts_json(&st, c.photo_id)).into_response())
}

pub async fn cutout_delete(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    let c = st.db.cutout(id).ok_or_else(not_found)?;
    let p = st.db.photo(c.photo_id).ok_or_else(not_found)?;
    if c.source == "user" {
        st.db.conn().execute("DELETE FROM cutouts WHERE id=?", [id])?;
    } else {
        st.db.conn().execute("UPDATE cutouts SET chosen=0 WHERE id=?", [id])?;
    }
    if c.chosen {
        apply_full(&st, &p, &c.format, None)?;
    }
    Ok(Json(cutouts_json(&st, c.photo_id)).into_response())
}

/// "Fertig" on the review page.
pub async fn photo_reviewed(State(st): State<Shared>, Path(id): Path<i64>) -> R {
    st.db.conn().execute("UPDATE photos SET reviewed=1 WHERE id=?", [id])?;
    Ok(Json(json!({ "ok": true })).into_response())
}

/// A chosen whole-panel cutout is what the frame shows: it becomes the photo's crop for that
/// orientation. Unchoosing the last one hands the orientation back to "auto".
fn apply_full(st: &Shared, p: &Photo, format: &str, crop: Option<Crop>) -> Result<(), ApiError> {
    let (crop_col, fit_col) = match format {
        "full_landscape" => ("crop_landscape", "fit_landscape"),
        "full_portrait" => ("crop_portrait", "fit_portrait"),
        _ => return Ok(()),
    };
    let c = st.db.conn();
    match crop {
        Some(cr) => {
            // other chosen cutouts of this format step aside: the frame can show only one
            c.execute(
                "UPDATE cutouts SET chosen=0 WHERE photo_id=? AND format=? AND chosen=1 AND NOT (x=? AND y=? AND w=? AND h=?)",
                params![p.id, format, cr.x, cr.y, cr.w, cr.h],
            )?;
            c.execute(&format!("UPDATE photos SET {crop_col}=?, {fit_col}='crop', rev=rev+1 WHERE id=?"), params![serde_json::to_string(&cr)?, p.id])?;
        }
        None => {
            let still: i64 =
                c.query_row("SELECT COUNT(*) FROM cutouts WHERE photo_id=? AND format=? AND chosen=1", params![p.id, format], |r| r.get(0))?;
            if still == 0 {
                c.execute(&format!("UPDATE photos SET {crop_col}=NULL, {fit_col}='auto', rev=rev+1 WHERE id=?"), [p.id])?;
            }
        }
    }
    Ok(())
}

// -- information layouts ---------------------------------------------------------------

#[derive(Deserialize)]
pub struct InfoPreviewQ {
    /// band | column | thirds
    layout: Option<String>,
    /// morning | afternoon | evening
    when: Option<String>,
    /// photo to use; default: the current slot's
    photo: Option<i64>,
    /// YYYY-MM-DD, to see a school day on a weekend
    date: Option<String>,
}

/// A simulated picture of one layout with the placeholder data, for judging the design.
pub async fn info_preview(State(st): State<Shared>, Query(q): Query<InfoPreviewQ>) -> Response {
    let st2 = st.clone();
    let res = blocking(move || -> anyhow::Result<Vec<u8>> {
        let sc = Sched::new(&st2.db);
        // "photo": the photo alone with the weather on it, as on a day without information
        let layout = match q.layout.as_deref().unwrap_or("quarter") {
            "photo" => None,
            l => Some(info::Layout::parse(l).ok_or_else(|| anyhow::anyhow!(tr!("unknown layout", "unbekanntes Layout")))?),
        };
        let t = now();
        let mut slot = sc.frame_slot(t).or_else(|| sc.next_slot(t)).ok_or_else(|| anyhow::anyhow!(tr!("no slot", "kein Termin")))?;
        slot.first_of_day = q.when.as_deref().is_none_or(|w| w == "morning");
        slot.evening = q.when.as_deref() == Some("evening");
        if let Some(d) = q.date.filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()) {
            slot.date = d;
        }
        let photo = match q.photo {
            Some(id) => st2.db.photo(id),
            // the picture of that day's matching slot (the afternoon one for "afternoon"),
            // else the one on the frame now
            None => {
                use chrono::TimeZone as _;
                let start = NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d")
                    .ok()
                    .and_then(|d| sc.tz.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest())
                    .map(|x| x.timestamp());
                let day = start.map(|s| sc.slots_between(s, s + 86400 - 1)).unwrap_or_default();
                let wanted = |s: &&SlotAt| match q.when.as_deref() {
                    Some("afternoon") => !s.first_of_day && !s.evening,
                    Some("evening") => s.evening,
                    _ => s.first_of_day,
                };
                day.iter().find(wanted).and_then(|s| sc.photo_for(s, false)).or_else(|| sc.photo_for(&slot, true))
            }
        }
        .ok_or_else(|| anyhow::anyhow!(tr!("no picture", "kein Bild")))?;
        let mut d = sc.s.display.clone();
        d.mount = if layout == Some(info::Layout::Strip) { "portrait_ccw".into() } else { "landscape".into() };
        let sc2 = Sched { db: sc.db, s: Settings { display: d, ..sc.s.clone() }, tz: sc.tz };
        match layout {
            Some(layout) => Ok(sc2.render_slot(&st2.paths, &slot, &photo, layout)?.sim_jpeg),
            None => {
                let date = chrono::NaiveDate::parse_from_str(&slot.date, "%Y-%m-%d")?;
                let data = sc2.slot_data(&slot, date, false);
                let r = info::render_overlay(&data.weather, &st2.paths.picture(&photo), photo.crop_for(false), photo.fit_for(false), sc2.caption(&photo).as_deref(), &sc2.s.display, &sc2.s.tone)?;
                Ok(r.sim_jpeg)
            }
        }
    })
    .await;
    match res {
        Ok(Ok(b)) => ([("content-type", "image/jpeg"), ("cache-control", "no-store")], b).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

// -- waste collection calendar by address -----------------------------------------------

#[derive(Deserialize)]
pub struct WasteBody {
    pub provider: String,
    #[serde(default)]
    pub town: String,
    #[serde(default)]
    pub street: String,
    #[serde(default)]
    pub number: String,
}

#[derive(Deserialize)]
pub struct HolidayPlacesQ {
    country: Option<String>,
}

/// Countries and a country's regions for the holiday settings. Germany's states are built in
/// for when OpenHolidays cannot be reached.
pub async fn holiday_places(State(st): State<Shared>, Query(q): Query<HolidayPlacesQ>) -> R {
    let country = q.country.unwrap_or_else(|| "DE".into()).trim().to_uppercase();
    let l = crate::i18n::lang();
    let v = blocking(move || {
        let countries = crate::holidays::countries(&st.db, l).map(|v| v.into_iter().map(|p| json!({"id": p.id, "label": p.label})).collect::<Vec<_>>());
        let regions = crate::holidays::regions(&st.db, &country, l).map(|v| v.into_iter().map(|p| json!({"id": p.id, "label": p.label})).collect::<Vec<_>>());
        let offline = countries.is_err() || regions.is_err();
        let countries = countries.unwrap_or_else(|_| vec![json!({"id": "DE", "label": tr!("Germany", "Deutschland")})]);
        let regions = match regions {
            Ok(r) => r,
            Err(_) if country == "DE" => states().iter().map(|(k, v)| json!({"id": format!("DE-{k}"), "label": v})).collect(),
            Err(_) => vec![],
        };
        json!({ "countries": countries, "regions": regions, "offline": offline })
    })
    .await?;
    Ok(Json(v).into_response())
}

/// The waste collection services and what each asks for.
pub async fn info_waste_providers() -> R {
    Ok(Json(json!({ "providers": sources::waste::list() })).into_response())
}

pub async fn info_waste_towns(State(st): State<Shared>, Json(b): Json<WasteBody>) -> R {
    let r = blocking(move || sources::waste::provider(&b.provider).and_then(|p| sources::waste::towns(&st.db, p))).await?;
    r.map(|items| Json(json!({ "items": items })).into_response()).map_err(|e| bad(&e.to_string()))
}

pub async fn info_waste_streets(State(st): State<Shared>, Json(b): Json<WasteBody>) -> R {
    if b.town.trim().is_empty() {
        return Err(bad(&tr!("Choose the town first.", "Erst den Ort wählen.")));
    }
    let r = blocking(move || sources::waste::provider(&b.provider).and_then(|p| sources::waste::streets(&st.db, p, &b.town))).await?;
    r.map(|(items, hint)| Json(json!({ "items": items, "hint": hint })).into_response()).map_err(|e| bad(&e.to_string()))
}

/// The iCal link for one address, to be added as a calendar.
pub async fn info_waste_feed(State(st): State<Shared>, Json(b): Json<WasteBody>) -> R {
    let r = blocking(move || {
        let url = sources::waste::provider(&b.provider).and_then(|p| sources::waste::feed(&st.db, p, &b.town, &b.street, &b.number))?;
        // the page sees stored links as masks only, so the server says whether it has this one
        let stored = st.db.settings().info.calendars.iter().any(|c| c.url.trim() == url);
        Ok::<_, anyhow::Error>((url, stored))
    })
    .await?;
    r.map(|(url, stored)| Json(json!({ "url": url, "stored": stored })).into_response()).map_err(|e| bad(&e.to_string()))
}

#[derive(Deserialize)]
pub struct SkiSearchBody {
    pub name: String,
}

/// Finds ski resorts by name in bergfex's index (loaded once a day).
pub async fn info_ski_search(State(st): State<Shared>, Json(b): Json<SkiSearchBody>) -> R {
    let st2 = st.clone();
    let r = blocking(move || sources::ski_search(&st2.db, &b.name)).await?;
    let resorts = r.map_err(|e| bad(&e.to_string()))?;
    Ok(Json(json!({ "resorts": resorts })).into_response())
}

// -- app icon as PNG ------------------------------------------------------------------

/// The app icon (web/icon.svg, the same shapes) as a PNG: Android installs a web app only
/// with 192 and 512 px PNG icons in its manifest.
pub fn icon_png(px: u32) -> Vec<u8> {
    fn rrect(x: f32, y: f32, l: f32, t: f32, w: f32, h: f32, r: f32) -> bool {
        if x < l || y < t || x > l + w || y > t + h {
            return false;
        }
        let cx = x.clamp(l + r, l + w - r);
        let cy = y.clamp(t + r, t + h - r);
        (x - cx).powi(2) + (y - cy).powi(2) <= r * r
    }
    fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
        let mut c = false;
        let mut j = poly.len() - 1;
        for i in 0..poly.len() {
            let ((xi, yi), (xj, yj)) = (poly[i], poly[j]);
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                c = !c;
            }
            j = i;
        }
        c
    }
    let hill = [(156.0, 330.0), (218.0, 260.0), (268.0, 306.0), (306.0, 270.0), (356.0, 330.0), (356.0, 420.0), (156.0, 420.0)];
    let paint = |x: f32, y: f32| -> Option<[u8; 3]> {
        let mut c = None;
        if rrect(x, y, 0.0, 0.0, 512.0, 512.0, 96.0) {
            c = Some([0xF4, 0xF2, 0xEC]);
        }
        if rrect(x, y, 136.0, 72.0, 240.0, 368.0, 14.0) {
            c = Some([0x1B, 0x1D, 0x1F]);
        }
        if rrect(x, y, 156.0, 92.0, 200.0, 328.0, 0.0) {
            c = Some([0xFF, 0xFF, 0xFF]);
        }
        if inside(&hill, x, y) {
            c = Some([0x1E, 0x6B, 0x2E]);
        }
        if (x - 300.0).powi(2) + (y - 170.0).powi(2) <= 900.0 {
            c = Some([0xEF, 0xDE, 0x44]);
        }
        if rrect(x, y, 156.0, 380.0, 200.0, 40.0, 0.0) {
            c = Some([0x21, 0x57, 0xBA]);
        }
        c
    };
    // 4×4 samples per pixel for smooth edges
    let s = 512.0 / px as f32;
    let img = image::RgbaImage::from_fn(px, px, |i, j| {
        let (mut acc, mut n) = ([0.0f32; 3], 0.0f32);
        for a in 0..4 {
            for b in 0..4 {
                if let Some(c) = paint((i as f32 + (a as f32 + 0.5) / 4.0) * s, (j as f32 + (b as f32 + 0.5) / 4.0) * s) {
                    for k in 0..3 {
                        acc[k] += c[k] as f32;
                    }
                    n += 1.0;
                }
            }
        }
        if n == 0.0 {
            return image::Rgba([0, 0, 0, 0]);
        }
        image::Rgba([(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8, (n / 16.0 * 255.0) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
}

/// The installed version, the newest on GitHub, and whether this server can update itself.
pub async fn update_check(State(st): State<Shared>) -> R {
    let latest = blocking(crate::update::latest).await?;
    let current = crate::update::CURRENT;
    let (latest, error) = match latest {
        Ok(l) => (Some(l), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let available = latest.as_ref().is_some_and(|l| crate::update::newer(&l.version, current));
    Ok(Json(json!({
        "current": current,
        "latest": latest,
        "available": available,
        "error": error,
        "cannot_apply": crate::update::cannot_apply(),
        "auto": st.db.get_kv(crate::update::KV_AUTO).as_deref() == Some("1"),
        "auto_blocked": crate::update::auto_blocked(),
    }))
    .into_response())
}

#[derive(serde::Deserialize)]
pub struct AutoReq {
    on: bool,
}

/// Switches the nightly automatic update on or off.
pub async fn update_auto(State(st): State<Shared>, Json(r): Json<AutoReq>) -> R {
    if r.on {
        if let Some(why) = crate::update::auto_blocked() {
            return Err(bad(&why));
        }
    }
    st.db.set_kv(crate::update::KV_AUTO, if r.on { "1" } else { "0" })?;
    st.db.event(
        "info",
        &if r.on {
            trh!("Automatic updates switched on (every night around 03:00)", "Automatische Updates eingeschaltet (jede Nacht gegen 3 Uhr)")
        } else {
            trh!("Automatic updates switched off", "Automatische Updates ausgeschaltet")
        },
        None,
    );
    Ok(Json(json!({ "auto": r.on })).into_response())
}

fn source_check_json(db: &crate::db::Db) -> Response {
    use crate::source_check as check;
    Json(json!({ "on": check::is_on(db), "last": check::last(db), "version": crate::update::CURRENT, "repo": crate::update::REPO })).into_response()
}

/// Whether the sources are checked now and then, and what the last look gave.
pub async fn source_check(State(st): State<Shared>) -> R {
    Ok(source_check_json(&st.db))
}

pub async fn source_check_switch(State(st): State<Shared>, Json(r): Json<AutoReq>) -> R {
    crate::source_check::switch(&st.db, r.on)?;
    Ok(source_check_json(&st.db))
}

/// Looks at every source now.
pub async fn source_check_run(State(st): State<Shared>) -> R {
    let st2 = st.clone();
    blocking(move || crate::source_check::run(&st2.db)).await?.ok_or_else(|| bad(&tr!("The check is running already.", "Die Prüfung läuft schon.")))?;
    Ok(source_check_json(&st.db))
}

#[derive(serde::Deserialize)]
pub struct UpdateReq {
    version: String,
}

/// Puts the given version in place and restarts (systemd starts the new program).
pub async fn update_apply(State(st): State<Shared>, Json(r): Json<UpdateReq>) -> R {
    let st2 = st.clone();
    blocking(move || crate::update::apply(&r.version, &st2.paths.data, &st2.db)).await?.map_err(|e| bad(&format!("{e:#}")))?;
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(800)).await;
        std::process::exit(0);
    });
    Ok(Json(json!({ "restarting": true })).into_response())
}

// -- frame app built and signed here -----------------------------------------------------------

pub async fn frame_app(State(st): State<Shared>) -> R {
    let v = blocking(move || {
        let mut v = crate::tizen::status(&st.db, &st.paths, server_url(st.port).as_deref());
        v["addresses"] = crate::net::addresses(st.port);
        v
    })
    .await?;
    Ok(Json(v).into_response())
}

/// author.p12 + distributor.p12 from Tizen Studio's certificate manager and their password(s).
pub async fn frame_cert_upload(State(st): State<Shared>, mut mp: Multipart) -> R {
    let (mut author, mut dist, mut pw, mut pw2) = (None, None, String::new(), String::new());
    while let Some(field) = mp.next_field().await.map_err(|e| bad(&e.to_string()))? {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field.bytes().await.map_err(|e| bad(&e.to_string()))?;
        match name.as_str() {
            "author" => author = Some(bytes.to_vec()),
            "distributor" => dist = Some(bytes.to_vec()),
            "password" => pw = String::from_utf8_lossy(&bytes).into_owned(),
            "password2" => pw2 = String::from_utf8_lossy(&bytes).into_owned(),
            _ => {}
        }
    }
    let (Some(author), Some(dist)) = (author, dist) else {
        return Err(bad(&tr!("Please choose both files: author.p12 and distributor.p12.", "Bitte beide Dateien wählen: author.p12 und distributor.p12.")));
    };
    if pw2.is_empty() {
        pw2 = pw.clone();
    }
    let a = crate::tizen::Signer::from_p12(&author, &pw).map_err(|e| bad(&format!("author.p12: {e}")))?;
    let d = crate::tizen::Signer::from_p12(&dist, &pw2).map_err(|e| bad(&format!("distributor.p12: {e}")))?;
    let v = blocking(move || crate::tizen::set_certificates(&st.db, &st.paths, server_url(st.port).as_deref(), a, d))
        .await?
        .map_err(|e| bad(&format!("{e:#}")))?;
    Ok(Json(v).into_response())
}

pub async fn frame_cert_delete(State(st): State<Shared>) -> R {
    blocking(move || crate::tizen::clear_certificates(&st.db)).await??;
    Ok(Json(json!({"ok": true})).into_response())
}

// -- Samsung certificate without Tizen Studio (see samsung.rs) ---------------------------------

/// The frame's DUID over sdb: first at the frames we know, then anywhere in our /24.
pub async fn frame_duid(State(st): State<Shared>) -> R {
    let v = blocking(move || {
        let known: Vec<std::net::IpAddr> = st.db.devices().iter().filter_map(|d| d.ip.as_deref()?.parse().ok()).collect();
        let own = crate::net::local_ip();
        crate::samsung::find_duid(&known, own)
    })
    .await?
    .map_err(|e| bad(&format!("{e:#}")))?;
    Ok(Json(json!({"ip": v.0.to_string(), "duid": v.1})).into_response())
}

#[derive(Deserialize)]
pub struct SamsungStart {
    duids: Vec<String>,
    origin: String,
}

pub async fn samsung_start(Json(b): Json<SamsungStart>) -> R {
    let duids: Vec<String> = b.duids.iter().map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).collect();
    if duids.is_empty() || duids.iter().any(|d| d.len() < 8 || d.len() > 64 || !d.chars().all(|c| c.is_ascii_alphanumeric())) {
        return Err(bad(&tr!("The device ID (DUID) consists of 8 to 64 letters and digits.", "Die Geräte-ID (DUID) besteht aus 8 bis 64 Buchstaben und Ziffern.")));
    }
    crate::samsung::helper_ps1(&b.origin, "x").map_err(|_| bad(&tr!("Invalid web app address", "Ungültige Adresse der Web-App")))?;
    let code = crate::samsung::start(duids, b.origin.clone());
    let o = &b.origin;
    Ok(Json(json!({
        "windows": format!("{o}/frame-cert/helper.cmd?c={code}"),
        "unix": format!("curl -fsS '{o}/frame-cert/helper.pl?c={code}' | perl"),
        "login_url": crate::samsung::LOGIN_URL,
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct CodeQuery {
    c: String,
}

pub async fn samsung_helper(Path(file): Path<String>, Query(q): Query<CodeQuery>) -> R {
    let origin = crate::samsung::origin_for(&q.c).ok_or_else(not_found)?;
    if !["helper.ps1", "helper.cmd", "helper.pl"].contains(&file.as_str()) {
        return Err(not_found());
    }
    // in the language the sign-in was started in (curl sends no Accept-Language)
    let l = crate::samsung::lang_for(&q.c).unwrap_or_else(crate::i18n::lang);
    let text = crate::i18n::scope(l, async {
        match file.as_str() {
            "helper.ps1" => crate::samsung::helper_ps1(&origin, &q.c),
            "helper.cmd" => crate::samsung::helper_cmd(&origin, &q.c),
            _ => crate::samsung::helper_pl(&origin, &q.c),
        }
    })
    .await
    .map_err(|e| bad(&e.to_string()))?;
    if file == "helper.cmd" {
        // to double-click on Windows (see samsung::helper_cmd)
        return Ok(([("content-type", "application/octet-stream"), ("cache-control", "no-store"), ("content-disposition", "attachment; filename=\"rahmen-samsung.cmd\"")], text).into_response());
    }
    Ok(([("content-type", "text/plain; charset=utf-8"), ("cache-control", "no-store")], text).into_response())
}

fn cert_page(ok: bool, msg: &str) -> Response {
    let (title, back) = if ok {
        (tr!("Certificate ready", "Zertifikat da"), "<script>setTimeout(()=>location.href='/#/app',2500)</script>")
    } else {
        (tr!("That did not work", "Das hat nicht geklappt"), "")
    };
    let lang = crate::i18n::lang().code();
    let link = tr!("Back to the frame app", "Zurück zur Rahmen-App");
    let html = format!(
        "<!doctype html><html lang={lang}><meta charset=utf-8><meta name=viewport content='width=device-width'><title>rahmen</title><body style='font-family:system-ui,sans-serif;max-width:36em;margin:3em auto;padding:0 1em'><h1>{title}</h1><p>{}</p><p><a href='/#/app'>{link}</a></p>{back}",
        msg.replace('&', "&amp;").replace('<', "&lt;")
    );
    ([("content-type", "text/html; charset=utf-8")], html).into_response()
}

/// The browser posts Samsung's sign-in answer here (via the helper's page).
pub async fn samsung_finish(State(st): State<Shared>, axum::Form(f): axum::Form<std::collections::HashMap<String, String>>) -> Response {
    let code = f.get("c").cloned().unwrap_or_default();
    let raw = f.get("raw").cloned().unwrap_or_default();
    let r = blocking(move || -> anyhow::Result<Value> {
        let (a, d) = crate::samsung::finish(&code, &raw)?;
        crate::tizen::set_certificates(&st.db, &st.paths, server_url(st.port).as_deref(), a, d)
    })
    .await;
    match r {
        Ok(Ok(v)) => {
            let ver = v["package"]["version"].as_str().unwrap_or("?").to_string();
            cert_page(true, &tr!("Samsung issued the certificate. Frame app {ver} is built and signed; the frame fetches it the next time it wakes up.", "Samsung hat das Zertifikat ausgestellt. Die Rahmen-App {ver} ist gebaut und signiert; der Rahmen holt sie beim nächsten Aufwachen."))
        }
        Ok(Err(e)) => cert_page(false, &format!("{e:#}")),
        Err(e) => cert_page(false, &e.1),
    }
}

#[cfg(test)]
mod tests {
    use crate::i18n::{scope, Lang};

    /// Texts made on the blocking thread follow the request's language, not the household's.
    #[tokio::test(flavor = "multi_thread")]
    async fn blocking_keeps_the_language() {
        let de = scope(Lang::De, async { super::blocking(|| tr!("no file", "keine Datei")).await.ok() }).await;
        assert_eq!(de.as_deref(), Some("keine Datei"));
        let en = scope(Lang::En, async { super::blocking(|| tr!("no file", "keine Datei")).await.ok() }).await;
        assert_eq!(en.as_deref(), Some("no file"));
    }

    /// The same on the single-threaded runtime the HTTP tests use.
    #[tokio::test]
    async fn blocking_on_current_thread() {
        let de = scope(Lang::De, async { super::blocking(|| tr!("no file", "keine Datei")).await.ok() }).await;
        assert_eq!(de.as_deref(), Some("keine Datei"));
    }
}
