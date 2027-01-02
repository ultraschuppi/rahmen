//! Picture addresses (#42): a small panel without our firmware. Whatever can show an image from
//! a URL (ESPHome `online_image`, a script on a Pi with an Inky panel, another firmware) fetches
//!
//!   GET /picture/<secret>.png      (home network only, `auth::lan_only`)
//!   200  PNG in the preset's pure inks, already dithered, in the panel's native orientation;
//!        `ETag`, `X-Sleep-Seconds` (when the picture changes next), `Cache-Control: no-store`
//!   304  unchanged (If-None-Match)
//!   204  nothing to show yet
//!   404  no such address
//!
//! It is a `devices` row of one of the presets in `panels.rs`, so mirroring the frame, pages of
//! its own and the way it hangs work as for any small panel. It is made in the web app only
//! (`picture_add`), never announced or paired; deleting the row ends it. Its secret is shown
//! once and stored as a hash. It reports no battery and has no planned wake: it fetches when it
//! likes, so it is never "missing".

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rand::Rng;
use rusqlite::params;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use crate::db::{now, Db, Device};
use crate::panels::{self, Hung, Small};
use crate::sched::Sched;
use crate::Shared;

const HASHED: &str = "sha256:";
const SECRET_LEN: usize = 32;
/// A client that asks again within this many seconds gets the answer it got before, without a
/// look at the schedule: a misconfigured loop must not keep the server drawing.
const FRESH: i64 = 30;

fn hash(secret: &str) -> String {
    let d = Sha256::digest(secret.as_bytes());
    format!("{HASHED}{}", d.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn random(n: usize) -> String {
    let mut r = rand::rng();
    (0..n).map(|_| r.sample(rand::distr::Alphanumeric) as char).collect()
}

/// Where a secret is fetched; the host comes from the web app or `net::server_url`.
pub fn path(secret: &str) -> String {
    format!("/picture/{secret}.png")
}

/// Adds a picture address of the preset `kind`. Answers the device and its secret (shown once).
pub fn add(db: &Db, kind: &str, name: &str) -> Result<(Device, String), String> {
    panels::picture(Some(kind)).ok_or_else(|| format!("unknown picture preset '{kind}'"))?;
    let name: String = name.trim().chars().take(40).collect();
    let id = format!("pic_{}", random(8).to_ascii_lowercase());
    let secret = random(SECRET_LEN);
    let t = now();
    db.conn()
        .execute(
            "INSERT INTO devices(device_id, name, kind, approved, token, token_given, first_seen) VALUES(?,?,?,1,?,1,?)",
            params![id, if name.is_empty() { None } else { Some(name) }, kind, hash(&secret), t],
        )
        .map_err(|e| e.to_string())?;
    let d = db.device(&id).ok_or("db")?;
    Ok((d, secret))
}

/// A new secret for the address `id`; the old one stops working at once.
pub fn renew(db: &Db, id: &str) -> Result<String, String> {
    let d = db.device(id).filter(|d| panels::picture(d.kind.as_deref()).is_some()).ok_or_else(|| format!("there is no picture address '{id}'"))?;
    let secret = random(SECRET_LEN);
    db.conn().execute("UPDATE devices SET token=? WHERE device_id=?", params![hash(&secret), d.device_id]).map_err(|e| e.to_string())?;
    forget(&d.device_id);
    Ok(secret)
}

/// The address a secret belongs to. Looked up by its hash: what the database holds and what
/// timing could tell is the hash, never the secret.
fn find(db: &Db, secret: &str) -> Option<(Device, &'static Small)> {
    if secret.len() != SECRET_LEN || !secret.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let id: String = {
        let c = db.conn();
        c.query_row("SELECT device_id FROM devices WHERE token=? AND approved=1", [hash(secret)], |r| r.get(0)).ok()?
    };
    let d = db.device(&id)?;
    let p = panels::picture(d.kind.as_deref())?;
    Some((d, p))
}

/// The panel's frame bytes as a PNG of its pure inks: 8-bit grey without alpha for a grey set
/// (0/255 for black and white, 16 levels for a Kindle), RGB otherwise.
pub fn png(p: &Small, frame: &[u8]) -> anyhow::Result<Vec<u8>> {
    let idx = p.unpack(frame);
    let mut out = std::io::Cursor::new(Vec::new());
    if p.inks.grey {
        let g = image::GrayImage::from_fn(idx.width(), idx.height(), |x, y| image::Luma([p.inks.pure[idx.get_pixel(x, y)[0] as usize][0]]));
        g.write_to(&mut out, image::ImageFormat::Png)?;
    } else {
        let rgb = image::RgbImage::from_fn(idx.width(), idx.height(), |x, y| image::Rgb(p.inks.pure[idx.get_pixel(x, y)[0] as usize]));
        rgb.write_to(&mut out, image::ImageFormat::Png)?;
    }
    Ok(out.into_inner())
}

#[derive(Clone)]
struct Answer {
    at: i64,
    wake_at: i64,
    picture: Option<(String, Arc<Vec<u8>>)>,
}

static LAST: Mutex<Option<HashMap<String, Answer>>> = Mutex::new(None);

fn remembered(id: &str) -> Option<Answer> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(id).cloned())
}

/// Drops what is kept in memory for an address that was removed or got a new secret.
pub fn forget(id: &str) {
    if let Some(m) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(id);
    }
}

fn remember(id: &str, a: &Answer) {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(id.to_string(), a.clone());
}

/// What the address shows now: from memory when asked again soon, else from `pages::show`.
fn answer(st: &Shared, d: &Device, p: &'static Small) -> anyhow::Result<Answer> {
    let t = now();
    let before = remembered(&d.device_id);
    if let Some(a) = before.as_ref().filter(|a| t - a.at < FRESH && t < a.wake_at) {
        return Ok(a.clone());
    }
    let sc = Sched::new(&st.db);
    let panel = Hung::new(p, &d.hangs(""));
    let shown = crate::pages::show(&sc, &st.paths, &d.device_id, &panel, t)?;
    let picture = match shown.frame {
        None => None,
        // the same frame as before: the PNG made then
        Some(f) => match before.and_then(|a| a.picture).filter(|(k, _)| *k == f.key) {
            Some(same) => Some(same),
            None => Some((f.key, Arc::new(png(p, &f.bytes)?))),
        },
    };
    let a = Answer { at: t, wake_at: shown.wake_at, picture };
    remember(&d.device_id, &a);
    Ok(a)
}

pub async fn serve(State(st): State<Shared>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Path(file): Path<String>, headers: HeaderMap) -> Response {
    let secret = file.strip_suffix(".png").unwrap_or(&file).to_string();
    let st2 = st.clone();
    let ip = addr.ip().to_string();
    let res = tokio::task::spawn_blocking(move || -> Option<(String, anyhow::Result<Answer>)> {
        let (d, p) = find(&st2.db, &secret)?;
        // a client polling fast does not write the database each time either
        if remembered(&d.device_id).is_none_or(|a| now() - a.at >= FRESH) {
            let _ = st2.db.conn().execute("UPDATE devices SET last_seen=?, ip=? WHERE device_id=?", params![now(), ip, d.device_id]);
        }
        Some((d.device_id.clone(), answer(&st2, &d, p)))
    })
    .await;
    let a = match res {
        Ok(Some((_, Ok(a)))) => a,
        Ok(None) => return (StatusCode::NOT_FOUND, "no such picture address").into_response(),
        Ok(Some((id, Err(e)))) => {
            let why = e.to_string();
            static SAID: Mutex<String> = Mutex::new(String::new());
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if *said != why {
                st.db.event("error", &trh!("Picture address failed: {why}", "Bildadresse fehlgeschlagen: {why}"), Some(&id));
                *said = why;
            }
            return (StatusCode::INTERNAL_SERVER_ERROR, [("x-sleep-seconds", "1800")], "render failed").into_response();
        }
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "render failed").into_response(),
    };
    let sleep = (a.wake_at - now()).max(60).to_string();
    let Some((key, bytes)) = a.picture else {
        return (StatusCode::NO_CONTENT, [("x-sleep-seconds", sleep), ("cache-control", "no-store".into())]).into_response();
    };
    let etag = format!("\"{key}\"");
    if headers.get("if-none-match").and_then(|v| v.to_str().ok()).unwrap_or("").replace("W/", "") == etag {
        return (StatusCode::NOT_MODIFIED, [("etag", etag), ("x-sleep-seconds", sleep), ("cache-control", "no-store".into())]).into_response();
    }
    ([("etag", etag), ("x-sleep-seconds", sleep), ("cache-control", "no-store".into()), ("content-type", "image/png".into())], (*bytes).clone()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app, library, AppState};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    async fn call(st: &Shared, method: &str, path: &str, headers: &[(&str, &str)], body: Value) -> (u16, HeaderMap, Vec<u8>) {
        call_from(st, "192.168.1.50:40000", method, path, headers, body).await
    }

    async fn call_from(st: &Shared, from: &str, method: &str, path: &str, headers: &[(&str, &str)], body: Value) -> (u16, HeaderMap, Vec<u8>) {
        let mut r = Request::builder().method(method).uri(path).header("content-type", "application/json");
        if !headers.iter().any(|(k, _)| *k == "host") {
            r = r.header("host", "192.168.1.10:8765");
        }
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        let mut req = r.body(Body::from(if body.is_null() { String::new() } else { body.to_string() })).unwrap();
        req.extensions_mut().insert(ConnectInfo(from.parse::<SocketAddr>().unwrap()));
        let resp = app(st.clone()).oneshot(req).await.unwrap();
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        (status, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    fn state() -> Shared {
        let dir = std::env::temp_dir().join(format!("rahmen-picture-{}", rand::random::<u64>()));
        let paths = library::Paths::new(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        Arc::new(AppState { db, paths, port: 8765, auth: Default::default() })
    }

    fn photo(st: &Shared) {
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 900, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, 120])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        library::add_bytes(&st.db, &st.paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();
    }

    #[tokio::test]
    async fn an_address_serves_its_picture_at_home_only() {
        let st = state();
        let (d, secret) = add(&st.db, "picture_spectra6_800x480", "Kitchen").unwrap();
        let url = path(&secret);
        // the database holds the hash, never the secret; the log does not name it either
        let stored = st.db.device(&d.device_id).unwrap().token.unwrap();
        assert!(stored.starts_with(HASHED) && !stored.contains(&secret));
        assert!(!d.missed_wake(now() + 86_400 * 30), "an address is never missing");

        // nothing in the library yet
        let (code, h, _) = call(&st, "GET", &url, &[], Value::Null).await;
        assert_eq!(code, 204);
        assert!(h.contains_key("x-sleep-seconds"));

        photo(&st);
        // asked again within FRESH: still the remembered answer; a new look after that
        LAST.lock().unwrap().as_mut().unwrap().clear();
        let (code, h, body) = call(&st, "GET", &url, &[], Value::Null).await;
        assert_eq!((code, h["content-type"].to_str().unwrap()), (200, "image/png"));
        assert_eq!(h["cache-control"], "no-store");
        let img = image::load_from_memory(&body).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (800, 480));
        assert!(img.pixels().all(|p| crate::inks::SPECTRA6.pure.contains(&p.0)), "only pure inks");
        let etag = h["etag"].to_str().unwrap().to_string();
        assert_eq!(call(&st, "GET", &url, &[("if-none-match", &etag)], Value::Null).await.0, 304);
        assert!(st.db.device(&d.device_id).unwrap().last_seen.is_some());

        // wrong, short or odd secrets: no such address
        for bad in ["/picture/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA.png", "/picture/x.png", "/picture/..%2F..%2Fetc.png"] {
            assert_eq!(call(&st, "GET", bad, &[], Value::Null).await.0, 404, "{bad}");
        }
        // never from outside: through a proxy, or by the tailnet name
        assert_eq!(call(&st, "GET", &url, &[("x-forwarded-for", "203.0.113.9")], Value::Null).await.0, 403);
        assert_eq!(call(&st, "GET", &url, &[("host", "pi.tail1.ts.net")], Value::Null).await.0, 403);
        assert_eq!(call(&st, "GET", &url, &[("forwarded", "for=203.0.113.9")], Value::Null).await.0, 403);
        // Tailscale Funnel or another proxy on the server itself: loopback, but forwarded
        assert_eq!(call_from(&st, "127.0.0.1:50000", "GET", &url, &[("x-forwarded-for", "203.0.113.9")], Value::Null).await.0, 403);
        // and never with a token of the API, whatever its scope
        let (_, tok) = crate::tokens::create(&st.db, "script", crate::tokens::Scope::All, "").unwrap();
        let bearer = format!("Bearer {tok}");
        assert_eq!(call(&st, "GET", "/picture/whatever.png", &[("authorization", &bearer)], Value::Null).await.0, 404);

        // a new secret ends the old one
        let fresh = renew(&st.db, &d.device_id).unwrap();
        assert!(remembered(&d.device_id).is_none(), "a new secret starts from nothing kept");
        assert_eq!(call(&st, "GET", &url, &[], Value::Null).await.0, 404);
        assert_eq!(call(&st, "GET", &path(&fresh), &[], Value::Null).await.0, 200);
        // removing the device ends it too
        st.db.conn().execute("DELETE FROM devices WHERE device_id=?", [&d.device_id]).unwrap();
        assert_eq!(call(&st, "GET", &path(&fresh), &[], Value::Null).await.0, 404);
    }

    #[tokio::test]
    async fn an_address_is_never_announced_or_paired() {
        let st = state();
        for hello in [json!({ "device_id": "pic_abcdefgh", "kind": "seeed_e1002" }), json!({ "device_id": "e1002_aabbcc", "kind": "picture_bw_800x480" }), json!({ "device_id": "x_1", "kind": "picture_spectra6_800x480" })] {
            assert_eq!(call(&st, "POST", "/api/v1/device/discover", &[], hello.clone()).await.0, 400, "{hello}");
        }
        st.db.set_kv("pairing_code", &json!({ "code": "123456", "until": now() + 600 }).to_string()).unwrap();
        let (code, _, _) = call(&st, "POST", "/api/v1/device/register", &[("x-pairing-code", "123456")], json!({ "device_id": "pic_abcdefgh", "kind": "picture_bw_800x480" })).await;
        assert_eq!(code, 400);
        // the device API does not take an address's secret, nor its stored hash
        let (d, secret) = add(&st.db, "picture_bw_800x480", "").unwrap();
        let hashed = st.db.device(&d.device_id).unwrap().token.unwrap();
        for t in [secret, hashed] {
            let bearer = format!("Bearer {t}");
            assert_eq!(call(&st, "GET", &format!("/api/v1/device/{}/frame", d.device_id), &[("authorization", &bearer)], Value::Null).await.0, 401);
        }
        assert!(add(&st.db, "seeed_e1002", "").is_err(), "only picture presets");
    }

    /// What a panel gets stays byte for byte as it was: a photo's frame in every mount with its
    /// PNG, and a board quantized to the pure inks. Changing a photo's needs a new `Small::key`
    /// or, as a new setting of the tone does, another `render_hash`.
    #[test]
    fn colour_and_black_and_white_output_is_pinned() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join(format!("rahmen-pin-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("p.png");
        image::RgbImage::from_fn(1200, 900, |x, y| image::Rgb([(x * 255 / 1199) as u8, (y * 255 / 899) as u8, ((x + y) % 256) as u8])).save(&photo).unwrap();
        let (d, t) = (crate::settings::Display::default(), crate::settings::Tone::default());
        let pin = |all: &[&'static panels::Small]| {
            let (mut photos, mut boards) = (Sha256::new(), Sha256::new());
            for (p, m) in all.iter().flat_map(|p| crate::settings::MOUNTS.iter().map(move |m| (*p, *m))) {
                let hung = Hung::new(p, m);
                let (frame, _) = hung.render(&photo, None, "crop", &d, &t).unwrap();
                photos.update(&frame);
                photos.update(png(p, &frame).unwrap());
                let board = crate::board::scaled(hung.w(), hung.h(), p.scale, |w, h| crate::board::draw(w, h, &p.inks.look(), "Pinned", &[crate::board::Slot { key: "x", tile: None }], "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin));
                boards.update(hung.pack(&p.inks.quantize(&board, p.inks.pure, false)));
            }
            [photos, boards].map(|h| h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
        };
        let (colour, bw) = (pin(&[&panels::E1002, &panels::PIC_S6, &panels::PIC_S6_LARGE]), pin(&[&panels::PIC_BW]));
        assert_eq!(colour, ["36a980db6f3b6a81", "0e5ea24726554c59"]);
        assert_eq!(bw, ["c236e04e9c172a82", "522294f106d24e95"]);
    }

    /// Tiles on a sharp screen are drawn at the 7.3" panel's density and enlarged (#49): on a
    /// Kindle Paperwhite they cover about four times the pixels, and every preset's scale fits.
    #[test]
    fn tiles_keep_their_size_on_sharp_screens() {
        for p in panels::ALL {
            assert!(p.scale >= 1 && p.w % p.scale == 0 && p.h % p.scale == 0, "{}", p.kind);
        }
        let p = &panels::PIC_KINDLE_HD;
        assert_eq!(p.scale, 2);
        let hung = Hung::flat(p);
        let slots = [crate::board::Slot { key: "x", tile: None }];
        let draw = |w, h| crate::board::draw(w, h, &p.inks.look(), "Pinned", &slots, "Battery 80 %", 1_798_000_100, chrono_tz::Europe::Berlin);
        let dark = |img: &image::RgbImage| img.pixels().filter(|px| px[0] < 128).count() as f64;
        let (big, plain) = (crate::board::scaled(hung.w(), hung.h(), p.scale, draw), draw(hung.w(), hung.h()));
        assert_eq!((big.width(), big.height()), (hung.w(), hung.h()));
        let ratio = dark(&big) / dark(&plain);
        assert!(ratio > 2.5, "ink grew only {ratio:.2}×");
    }

    /// A Kindle (#46): an 8-bit grey PNG without alpha in its own portrait buffer, sixteen levels
    /// by luminance, drawn like black and white, and upright unless told otherwise.
    #[test]
    fn a_kindle_gets_sixteen_greys_standing_up() {
        use crate::inks::GREY16;
        assert_eq!((GREY16.pure[0], GREY16.pure[1], GREY16.pure[2], GREY16.pure[15]), ([0; 3], [255; 3], [17; 3], [238; 3]));
        let lk = GREY16.look();
        assert_eq!((lk.good, lk.warn, lk.bad), ([0; 3], [0; 3], [0; 3]), "greys are no colours");
        assert!(GREY16.pure.contains(&lk.accent));
        // by luminance: pure green is lighter than pure blue
        let px = |c: [u8; 3]| GREY16.quantize(&image::RgbImage::from_pixel(1, 1, image::Rgb(c)), GREY16.pure, false).get_pixel(0, 0)[0] as usize;
        assert_eq!(GREY16.pure[px([0, 255, 0])][0], 153); // 0.587 · 255 = 149.7 → 153
        assert_eq!(GREY16.pure[px([0, 0, 255])][0], 34); // 0.114 · 255 = 29.1 → 34
        assert_eq!((px([0, 0, 0]), px([255, 255, 255])), (0, 1));

        let dir = std::env::temp_dir().join(format!("rahmen-kindle-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("p.png");
        image::RgbImage::from_fn(900, 1200, |x, y| image::Rgb([(x * 255 / 899) as u8, (y * 255 / 1199) as u8, 90])).save(&photo).unwrap();
        let (d, t) = (crate::settings::Display::default(), crate::settings::Tone::default());
        for p in [&panels::PIC_KINDLE, &panels::PIC_KINDLE_HD] {
            assert!(panels::is_picture("pic_x", Some(p.kind)) && p.upright && p.w < p.h);
            let dev = Db::open(&dir.join(format!("{}.db", p.key))).unwrap();
            let (dv, _) = add(&dev, p.kind, "").unwrap();
            assert_eq!(dev.device(&dv.device_id).unwrap().hangs("landscape"), "portrait_cw", "a Kindle stands by default");
            let up = Hung::flat(p);
            assert_eq!((up.w(), up.h()), (p.w, p.h));
            let (frame, _) = up.render(&photo, None, "crop", &d, &t).unwrap();
            let bytes = png(p, &frame).unwrap();
            let dec = png::Decoder::new(std::io::Cursor::new(&bytes)).read_info().unwrap();
            assert_eq!((dec.info().color_type, dec.info().bit_depth), (png::ColorType::Grayscale, png::BitDepth::Eight));
            let img = image::load_from_memory(&bytes).unwrap().to_luma8();
            assert_eq!(img.dimensions(), (p.w, p.h));
            let levels: std::collections::BTreeSet<u8> = img.pixels().map(|v| v[0]).collect();
            assert!(levels.iter().all(|v| v % 17 == 0) && levels.len() > 8, "{levels:?}");
            // every way of hanging comes back as it was drawn, the buffer always standing
            for m in crate::settings::MOUNTS {
                let hung = Hung::new(p, m);
                assert_eq!((hung.w() < hung.h()), m.starts_with("portrait"), "{m}");
                let mut idx = image::GrayImage::from_pixel(hung.w(), hung.h(), image::Luma([1]));
                idx.put_pixel(0, 0, image::Luma([0]));
                let raw = hung.pack(&idx);
                assert_eq!(raw.len(), (p.w * p.h / 2) as usize, "{m}");
                assert_eq!(hung.unpack(&raw), idx, "{m}");
            }
            // upright the wall's top left is the buffer's
            let mut idx = image::GrayImage::from_pixel(p.w, p.h, image::Luma([1]));
            idx.put_pixel(0, 0, image::Luma([0]));
            assert_eq!(Hung::flat(p).pack(&idx)[0], 0x01);
        }
    }

    #[test]
    fn black_and_white_is_one_bit_grey_and_every_preset_draws() {
        for p in panels::ALL.iter().filter(|p| !p.firmware) {
            let idx = image::GrayImage::from_fn(p.w, p.h, |x, _| image::Luma([(x % p.inks.pure.len() as u32) as u8]));
            let img = image::load_from_memory(&png(p, &p.pack(&idx)).unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (p.w, p.h), "{}", p.kind);
            if p.inks.pure.len() == 2 {
                assert!(img.as_luma8().is_some_and(|g| g.pixels().all(|v| v[0] == 0 || v[0] == 255)), "{}", p.kind);
            }
        }
    }
}

#[cfg(test)]
mod examples {
    use super::*;

    /// What each preset returns for a photo, and a board of tiles on black and white:
    /// cargo test --release picture_examples -- --ignored --nocapture
    #[test]
    #[ignore]
    fn picture_examples() {
        let dir = std::env::temp_dir().join(format!("rahmen-picture-ex-{}", rand::random::<u64>()));
        let paths = crate::library::Paths::new(&dir).unwrap();
        let db = Db::open(&dir.join("rahmen.db")).unwrap();
        let mut jpg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(1600, 1000, |x, y| image::Rgb([(x / 7) as u8, (y / 4) as u8, (255 - x / 7) as u8])).write_to(&mut jpg, image::ImageFormat::Jpeg).unwrap();
        crate::library::add_bytes(&db, &paths, jpg.get_ref(), "test.jpg", "upload", None).unwrap();
        let sc = Sched::new(&db);
        for p in panels::ALL.iter().filter(|p| !p.firmware) {
            let (d, _) = add(&db, p.kind, "").unwrap();
            let f = crate::pages::show(&sc, &paths, &d.device_id, &Hung::flat(p), now()).unwrap().frame.unwrap();
            let out = dir.join(format!("{}.png", p.kind));
            std::fs::write(&out, png(p, &f.bytes).unwrap()).unwrap();
            println!("{}", out.display());
        }
        let (d, _) = add(&db, panels::PIC_BW.kind, "").unwrap();
        let mut cfg: crate::pages::PanelConfig = serde_json::from_value(serde_json::json!({
            "mode": "own",
            "pages": { "board": { "kind": "board", "title": "Today", "tiles": ["rahmen.weather", "rahmen.today", "rahmen.tomorrow"] } },
            "schedule": [{ "from": "00:00", "page": "board" }]
        }))
        .unwrap();
        crate::pages::save_config(&db, &d.device_id, &mut cfg).unwrap();
        let f = crate::pages::show(&sc, &paths, &d.device_id, &Hung::new(&panels::PIC_BW, "landscape"), now()).unwrap().frame.unwrap();
        let out = dir.join("picture_bw_board.png");
        std::fs::write(&out, png(&panels::PIC_BW, &f.bytes).unwrap()).unwrap();
        println!("{}", out.display());
    }
}
