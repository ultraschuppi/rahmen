//! rahmen firmware for small e-paper panels (the reTerminals E1001 and E1002, see `board/`).
//!
//! Each wake-up: join the Wi-Fi, ask the server for the picture, paint it if it changed, then
//! deep sleep for as long as the server said. A button wakes the device early. Without a Wi-Fi
//! to join, or when asked for at start, it goes into setup mode instead (`setup.rs`).
//!
//! The server is rahmen (github.com/ultraschuppi/rahmen): `POST /api/v1/device/discover`
//! announces the panel and returns a token once somebody connected it in the web app;
//! `GET /api/v1/device/<id>/frame` with that token returns the picture. The panel finds the
//! server on the network by itself (`find.rs`) unless an address was entered.

mod board;
mod config;
mod display;
mod find;
mod improv;
mod ota;
mod setup;
mod text;

use std::time::Duration;

use anyhow::{bail, Context, Result};
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection};
use esp_idf_svc::http::Method;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sys;
use esp_idf_svc::wifi::{AuthMethod, BlockingWifi, ClientConfiguration, Configuration as WifiConfig, EspWifi};

use board::{Panel, BITS, FRAME_BITS, HEIGHT, WIDTH};
use config::{Settings, Store};

/// Sleep after a failed attempt (no Wi-Fi, server away), in seconds.
const RETRY_SECONDS: u32 = 300;
/// While nobody has connected the panel on the server: ask every minute at first, then rarely.
const WAIT_SECONDS: u32 = 60;
const WAIT_PATIENCE: u32 = 30;
const WAIT_SECONDS_LATER: u32 = 1800;
/// Limits for what the server may ask for.
const SLEEP_RANGE: std::ops::RangeInclusive<u32> = 60..=86_400;
/// Letters that fit on a line of the panel's own texts.
const LINE: usize = 38;

fn main() {
    sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("rahmen firmware {} for {}", ota::build(), board::NAME);

    let sleep = match run() {
        Ok(sleep) => sleep,
        Err(e) => {
            log::error!("{e:#}");
            Some(RETRY_SECONDS)
        }
    };
    deep_sleep(sleep);
}

/// One wake-up. Returns how long to sleep; `None` sleeps until the button is pressed.
fn run() -> Result<Option<u32>> {
    let mut hw = board::take()?;
    log::info!("battery {} mV", hw.battery_mv);

    let sysloop = EspSystemEventLoop::take()?;
    let nvs_partition = EspDefaultNvsPartition::take()?;
    let store = Store::new(nvs_partition.clone())?;
    let settings = store.settings();
    let wifi = BlockingWifi::wrap(EspWifi::new(hw.modem, sysloop.clone(), Some(nvs_partition))?, sysloop)?;

    let sleep = if hw.setup_wanted || !settings.is_complete() {
        log::info!("entering setup mode");
        // Returns only when nobody used it; then sleep until the button is pressed.
        let serial = hw.serial.take().context("the serial line is taken")?.open()?;
        setup::run(wifi, store, &mut hw.panel, serial)?;
        None
    } else {
        match fetch_and_show(wifi, &settings, &store, hw.battery_mv, &mut hw.panel) {
            Ok(sleep) => {
                store.confirm()?;
                Some(sleep)
            }
            // Right after setup somebody is watching and waiting: say what went wrong instead of
            // retrying silently. Later failures (router restarting, server away) keep the picture.
            Err(e) if store.fresh() => {
                log::error!("{e:#}");
                show_setup_problem(&mut hw.panel, &store.settings(), &format!("{e:#}"))?;
                None
            }
            Err(e) => return Err(e),
        }
    };

    hw.light.set(false);
    Ok(sleep)
}

/// Asks the server for the picture and paints it if it is not the one already shown.
/// Returns the seconds to sleep.
fn fetch_and_show(mut wifi: BlockingWifi<EspWifi<'static>>, settings: &Settings, store: &Store, battery_mv: u32, panel: &mut Panel) -> Result<u32> {
    wifi.set_configuration(&WifiConfig::Client(ClientConfiguration {
        ssid: settings.ssid.as_str().try_into().map_err(|_| anyhow::anyhow!("Wi-Fi name is too long"))?,
        password: settings.password.as_str().try_into().map_err(|_| anyhow::anyhow!("Wi-Fi password is too long"))?,
        auth_method: if settings.password.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.connect().context("joining the Wi-Fi")?;
    wifi.wait_netif_up().context("waiting for an address")?;
    let mac = wifi.wifi().sta_netif().get_mac()?;
    let id = format!("{}_{:02x}{:02x}{:02x}", board::ID_PREFIX, mac[3], mac[4], mac[5]);
    log::info!("Wi-Fi up, I am {id}");

    let mut token = store.token();
    let mut server = settings.server.clone();
    // After a setup the panel may be somewhere else: the token only ever goes to the server it
    // came from. That server has to show itself (and be the one entered, if one was entered);
    // otherwise the token is dropped and the panel asks to be connected like a new one.
    if store.fresh() && !token.is_empty() {
        let own = find::server(Some(&find::Known { id: &id, token: &token }));
        match own {
            Some(own) if server.is_empty() || server == own => {
                server = own;
                store.set_server(&server)?;
            }
            _ => {
                log::warn!("my server is not here: forgetting its token");
                store.set_token("")?;
                token.clear();
            }
        }
    }
    // No address was entered: rahmen is somewhere on this network.
    if server.is_empty() {
        server = find::server(own_server(&id, &token).as_ref()).context("looking for rahmen: no server answered on this Wi-Fi")?;
        store.set_server(&server)?;
    }

    if token.is_empty() {
        let answer = match discover(&server, &id, &mac) {
            Err(e) => {
                // The server may have moved (a new address from the router): look for it once.
                server = moved(&server, None, store).ok_or(e)?;
                discover(&server, &id, &mac)?
            }
            Ok(answer) => answer,
        };
        match answer {
            Some(t) => {
                log::info!("the server knows me now");
                store.set_token(&t)?;
                token = t;
            }
            None => {
                // Paint the hint once, then only ask.
                let waits = store.waits();
                log::info!("nobody has connected this panel on the server yet (asked {} times)", waits + 1);
                drop(wifi);
                if waits == 0 {
                    show_waiting(panel, &server, &id)?;
                }
                store.set_waits(waits + 1)?;
                return Ok(if waits < WAIT_PATIENCE { WAIT_SECONDS } else { WAIT_SECONDS_LATER });
            }
        }
    }

    // Said only where there is a choice; a server that does not know the word sends `BITS`.
    let bits = if FRAME_BITS != BITS && panel.takes_frame_bits() { format!("&bits={FRAME_BITS}") } else { String::new() };
    let shown = store.etag();
    let bearer = format!("Bearer {token}");
    let ask = |server: &str| -> Result<EspHttpConnection> {
        let url = format!("{server}/api/v1/device/{id}/frame?battery_mv={battery_mv}&fw={}{bits}", ota::build());
        let mut http = EspHttpConnection::new(&HttpConfig { timeout: Some(Duration::from_secs(30)), ..Default::default() })?;
        http.initiate_request(Method::Get, &url, &[("If-None-Match", shown.as_str()), ("Authorization", bearer.as_str())]).context("reaching the server")?;
        http.initiate_response().context("reaching the server")?;
        Ok(http)
    };
    let mut http = match ask(&server) {
        Err(e) => {
            server = moved(&server, own_server(&id, &token).as_ref(), store).ok_or(e)?;
            ask(&server)?
        }
        Ok(http) => http,
    };

    let sleep = http
        .header("X-Sleep-Seconds")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|s| s.clamp(*SLEEP_RANGE.start(), *SLEEP_RANGE.end()))
        .unwrap_or(RETRY_SECONDS);
    let etag = http.header("ETag").unwrap_or("").to_owned();

    if matches!(http.status(), 200 | 204 | 304) {
        // Wi-Fi and server work with this firmware: keep it.
        ota::confirm_running();
        if let Some(offered) = http.header("X-Firmware").map(str::to_owned) {
            if !store.may_try_firmware(&offered) {
                log::warn!("update: {offered} did not install or did not stay, not trying again");
            } else {
                drop(http);
                store.count_firmware_try(&offered)?;
                // Restarts into the new firmware; the picture follows after that.
                let Err(e) = ota::install(&server, &id, &token, &offered, store);
                // It did not work: the running firmware is untouched, go on with the picture.
                log::warn!("update: {e:#}");
                http = ask(&server)?;
            }
        }
    }

    match http.status() {
        304 => log::info!("picture unchanged, no refresh"),
        204 => log::info!("the server has no picture yet"),
        401 => {
            // Removed on the server, or another server: start over and ask to be connected.
            store.set_token("")?;
            log::warn!("the server does not know this panel any more");
            return Ok(WAIT_SECONDS);
        }
        200 => {
            let bits = http.header("X-Bits").map_or(Ok(BITS), |v| v.parse::<usize>()).unwrap_or(0);
            if bits != BITS && bits != FRAME_BITS {
                bail!("the picture is in a format this firmware does not know");
            }
            let length = WIDTH * bits / 8 * HEIGHT;
            // Straight from the network to the panel: a frame does not fit into RAM next to Wi-Fi.
            panel.begin(bits)?;
            let mut buf = [0u8; 1024];
            let mut total = 0;
            loop {
                let n = http.read(&mut buf).context("reading the picture")?;
                if n == 0 {
                    break;
                }
                total += n;
                if total > length {
                    break;
                }
                panel.write(&buf[..n])?;
            }
            drop(http);
            // The radio is not needed while the panel refreshes.
            drop(wifi);
            if total != length {
                // Nothing was refreshed, so the old picture stays.
                panel.sleep()?;
                bail!("picture has {total} bytes instead of {length}");
            }
            panel.refresh()?;
            panel.sleep()?;
            if !etag.is_empty() {
                store.set_etag(&etag)?;
            }
            log::info!("new picture shown");
        }
        other => bail!("server answered {other}"),
    }
    Ok(sleep)
}

/// What the server has to prove when the panel looks for it: nothing while the panel has no
/// token; with one, only the server that knows it will do.
fn own_server<'a>(id: &'a str, token: &'a str) -> Option<find::Known<'a>> {
    (!token.is_empty()).then_some(find::Known { id, token })
}

/// The server did not answer at its address: where it is now, if it answers somewhere else.
fn moved(old: &str, known: Option<&find::Known>, store: &Store) -> Option<String> {
    let found = find::server(known).filter(|f| f != old)?;
    log::warn!("the server moved from {old} to {found}");
    store.set_server(&found).ok()?;
    Some(found)
}

/// Announces the panel to the server. Returns its token once somebody connected it there.
fn discover(server: &str, id: &str, mac: &[u8; 6]) -> Result<Option<String>> {
    let mac: Vec<String> = mac.iter().map(|b| format!("{b:02x}")).collect();
    let body = format!(
        r#"{{"device_id":"{id}","mac":"{}","kind":"{}","name":"{}","fw_version":"{}"}}"#,
        mac.join(":"),
        board::KIND,
        board::NAME,
        ota::build()
    );
    let length = body.len().to_string();
    let mut http = EspHttpConnection::new(&HttpConfig { timeout: Some(Duration::from_secs(20)), ..Default::default() })?;
    let url = format!("{server}/api/v1/device/discover");
    http.initiate_request(Method::Post, &url, &[("Content-Type", "application/json"), ("Content-Length", length.as_str())])
        .context("reaching the server")?;
    let mut sent = 0;
    while sent < body.len() {
        sent += http.write(&body.as_bytes()[sent..]).context("reaching the server")?;
    }
    http.initiate_response().context("reaching the server")?;
    if http.status() != 200 {
        bail!("server answered {} to the announcement", http.status());
    }
    let mut answer = Vec::new();
    let mut buf = [0u8; 256];
    while answer.len() < 2048 {
        let n = http.read(&mut buf).context("reading the server's answer")?;
        if n == 0 {
            break;
        }
        answer.extend_from_slice(&buf[..n]);
    }
    Ok(json_string(&String::from_utf8_lossy(&answer), "device_token"))
}

/// The text value of `key` in a flat JSON object; enough for the one answer we read.
fn json_string(json: &str, key: &str) -> Option<String> {
    let rest = &json[json.find(&format!("\"{key}\""))? + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let value = &rest[..rest.find('"')?];
    (!value.is_empty()).then(|| value.to_owned())
}

fn fit(s: &str) -> String {
    s.chars().take(LINE).collect()
}

/// Tells on the panel that the server waits for somebody to connect it, with a code that
/// leads a phone to the right page.
fn show_waiting(panel: &mut Panel, server: &str, id: &str) -> Result<()> {
    let short = server.trim_start_matches("http://");
    let (server_line, id_line) = (format!("  {}", short.chars().take(24).collect::<String>()), fit(&format!("  {id}")));
    let page = text::Page::with_code(
        &[
            "Almost there",
            "",
            "This panel found rahmen at",
            &server_line,
            "",
            "Scan the code, or open",
            "that address in a browser, go to",
            "Settings > Frame and connect",
            &id_line,
            "",
            "The panel asks again every minute.",
            board::HINT_RETRY,
        ],
        &format!("{server}/#/rahmen"),
    );
    panel.init()?;
    panel.show(|y, row| page.row(y, row))?;
    panel.sleep()
}

/// Tells on the panel that the settings from the setup did not lead to a picture.
fn show_setup_problem(panel: &mut Panel, settings: &Settings, error: &str) -> Result<()> {
    let wifi_line = fit(&format!("  Wi-Fi:  {}", settings.ssid));
    let server_line = fit(&format!("  Server: {}", if settings.server.is_empty() { "not found" } else { &settings.server }));
    let reason = if error.starts_with("joining the Wi-Fi") || error.starts_with("waiting for an address") {
        "Could not join the Wi-Fi."
    } else if error.starts_with("looking for rahmen") {
        "Joined the Wi-Fi, found no rahmen."
    } else {
        "Joined the Wi-Fi, but got no picture."
    };
    let detail = fit(error);
    let page = text::Page::new(&[
        "rahmen setup did not work",
        "",
        reason,
        &wifi_line,
        &server_line,
        "",
        &detail,
        "",
        "To check password and address:",
        board::HINT_SETUP[0],
        board::HINT_SETUP[1],
        board::HINT_RETRY,
    ]);
    panel.init()?;
    panel.show(|y, row| page.row(y, row))?;
    panel.sleep()
}

/// Sleeps for `seconds` (or without limit) or until the button is pressed; the device then
/// starts from the top again.
fn deep_sleep(seconds: Option<u32>) -> ! {
    match seconds {
        Some(s) => log::info!("sleeping for {s} s, the button wakes me earlier"),
        None => log::info!("sleeping until the button is pressed"),
    }
    unsafe {
        sys::rtc_gpio_pullup_en(board::WAKE_PIN);
        sys::rtc_gpio_pulldown_dis(board::WAKE_PIN);
        sys::esp_sleep_enable_ext1_wakeup(1u64 << board::WAKE_PIN, sys::esp_sleep_ext1_wakeup_mode_t_ESP_EXT1_WAKEUP_ANY_LOW);
        if let Some(s) = seconds {
            sys::esp_sleep_enable_timer_wakeup(s as u64 * 1_000_000);
        }
        sys::esp_deep_sleep_start();
    }
}
