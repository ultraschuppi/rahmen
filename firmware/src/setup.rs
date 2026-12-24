//! Setup mode: how a panel learns which Wi-Fi to join. Two ways lead there at the same time:
//!
//! - With a phone: the device opens its own Wi-Fi and the panel shows its name, its password and
//!   a code to scan. A page opens there (by itself on most phones) that asks for the Wi-Fi.
//! - With the USB cable: the web installer sends the Wi-Fi over the serial line (`improv.rs`);
//!   the panel tries it at once and tells the browser where to go next.
//!
//! The server's address is optional in both: the panel looks for rahmen on the network.
//! Saving restarts the device.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::uart::UartDriver;
use esp_idf_svc::http::server::{Configuration as ServerConfig, EspHttpServer};
use esp_idf_svc::ipv4::{Configuration as IpConfiguration, Ipv4Addr, Mask, RouterConfiguration, Subnet};
use esp_idf_svc::netif::{EspNetif, NetifConfiguration};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use esp_idf_svc::sys;
use esp_idf_svc::wifi::{
    AccessPointConfiguration, AuthMethod, BlockingWifi, ClientConfiguration, Configuration as WifiConfig, EspWifi,
};

use crate::board::{self, Panel};
use crate::config::{Settings, Store, MAX_PASSWORD, MAX_SERVER, MAX_SSID};
use crate::improv::{self, Command};
use crate::text::Page;
use crate::{find, ota};

const AP_SSID: &str = "rahmen-setup";
/// Address of the device in its own Wi-Fi (the default of the Wi-Fi driver).
const AP_IP: [u8; 4] = [192, 168, 71, 1];
const AP_ADDRESS: &str = "http://192.168.71.1";
/// Setup mode ends by itself, so a forgotten device does not drain its battery.
const TIMEOUT: Duration = Duration::from_secs(600);
const MAX_NETWORKS: usize = 15;
const HTML_HEADERS: [(&str, &str); 1] = [("Content-Type", "text/html; charset=utf-8")];
/// Where the browser goes after setup over USB: the page with the Connect button.
const SERVER_PAGE: &str = "/#/rahmen";

#[derive(Clone)]
struct Network {
    name: String,
    signal: i8,
    secured: bool,
}

type Networks = Arc<Mutex<Vec<Network>>>;

/// Runs setup mode until settings were saved (then restarts and never returns) or [`TIMEOUT`].
pub fn run(mut wifi: BlockingWifi<EspWifi<'static>>, store: Store, panel: &mut Panel, serial: UartDriver<'static>) -> Result<()> {
    let current = store.settings();

    // The cable first: the web installer asks within seconds of the start.
    let networks: Networks = Arc::default();
    let (wanted_tx, wanted) = channel::<(String, String)>();
    let (outcome_tx, outcome) = channel::<Option<String>>();
    let for_serial = networks.clone();
    std::thread::Builder::new().stack_size(8192).spawn(move || serve_serial(serial, for_serial, wanted_tx, outcome))?;
    // Log lines share the wire with that conversation: only what matters from here on.
    log::set_max_level(log::LevelFilter::Warn);
    unsafe { sys::esp_log_level_set(c"*".as_ptr(), sys::esp_log_level_t_ESP_LOG_WARN) };

    *networks.lock().unwrap() = scan(&mut wifi);
    let names: Vec<String> = networks.lock().unwrap().iter().map(|n| n.name.clone()).collect();

    // A fresh password each time, shown only on the panel: what is typed into the page then
    // travels encrypted.
    let ap_password = format!("{:08}", unsafe { sys::esp_random() } % 100_000_000);
    let access_point = WifiConfig::AccessPoint(AccessPointConfiguration {
        ssid: AP_SSID.try_into().map_err(|_| anyhow!("access point name too long"))?,
        password: ap_password.as_str().try_into().map_err(|_| anyhow!("access point password too long"))?,
        auth_method: AuthMethod::WPA2Personal,
        ..Default::default()
    });
    // Phones are told to ask this device for names (the library's default is a name server on
    // the internet, which nobody reaches from here): only then do they notice that this Wi-Fi
    // wants them to open a page, and open it.
    let [a, b, c, d] = AP_IP;
    let here = Ipv4Addr::new(a, b, c, d);
    let router = RouterConfiguration { subnet: Subnet { gateway: here, mask: Mask(24) }, dhcp_enabled: true, dns: Some(here), secondary_dns: None };
    // its own key: the one it replaces still exists while this one is made
    let key = "WIFI_AP_SETUP".try_into().map_err(|_| anyhow!("netif key too long"))?;
    let netif = EspNetif::new_with_conf(&NetifConfiguration { key, ip_configuration: Some(IpConfiguration::Router(router)), ..NetifConfiguration::wifi_default_router() })?;
    wifi.wifi_mut().swap_netif_ap(netif)?;
    wifi.set_configuration(&access_point)?;
    wifi.start()?;
    wifi.wait_netif_up()?;

    let saved = Arc::new(AtomicBool::new(false));
    let store = Arc::new(Mutex::new(store));
    let mut server = EspHttpServer::new(&ServerConfig { uri_match_wildcard: true, ..Default::default() })?;

    let form = form_page(&current, !current.password.is_empty(), &names, None);
    server.fn_handler("/", Method::Get, move |req| -> Result<()> {
        req.into_response(200, None, &HTML_HEADERS)?.write_all(form.as_bytes())?;
        Ok(())
    })?;

    let (saved_flag, names_again, store_for_page, before) = (saved.clone(), names.clone(), store.clone(), current.clone());
    server.fn_handler("/save", Method::Post, move |mut req| -> Result<()> {
        let mut body = [0u8; 1024];
        let mut len = 0;
        while len < body.len() {
            match req.read(&mut body[len..])? {
                0 => break,
                n => len += n,
            }
        }
        let mut new = Settings::default();
        for (key, value) in parse_form(&body[..len]) {
            match key.as_str() {
                "ssid" => new.ssid = value.trim().to_owned(),
                "password" => new.password = value,
                "server" => new.server = value.trim().trim_end_matches('/').to_owned(),
                _ => {}
            }
        }
        // the same Wi-Fi as before and no password typed: the stored one stays
        if new.password.is_empty() && !new.ssid.is_empty() && new.ssid == before.ssid {
            new.password = before.password.clone();
        }
        let page = match check(&new) {
            Err(problem) => form_page(&new, false, &names_again, Some(problem)),
            Ok(()) => {
                store_for_page.lock().unwrap().save(&new)?;
                saved_flag.store(true, Ordering::Relaxed);
                page("<h1>Saved</h1><p>The panel restarts now, joins the Wi-Fi and looks for rahmen. \
                      Within a minute it shows either a picture or what to do next. You can leave \
                      this Wi-Fi now.</p>")
            }
        };
        req.into_response(200, None, &HTML_HEADERS)?.write_all(page.as_bytes())?;
        Ok(())
    })?;

    // Phones ask for some address to find out whether this Wi-Fi leads anywhere; sent to the
    // page, they open it by themselves. Every name resolves to this device for the same reason.
    server.fn_handler("/*", Method::Get, move |req| -> Result<()> {
        req.into_response(302, None, &[("Location", AP_ADDRESS)])?;
        Ok(())
    })?;
    if let Err(e) = std::thread::Builder::new().stack_size(4096).spawn(answer_every_name) {
        log::warn!("setup: no name service: {e}");
    }

    // The page already answers while the panel takes its half minute to show the instructions.
    let password_line = format!("   Password: {ap_password}");
    let address_line = format!("   If not: {AP_ADDRESS}");
    let instructions = Page::with_code(
        &[
            "rahmen setup",
            "",
            "1. Join this Wi-Fi:",
            "   Name: rahmen-setup",
            &password_line,
            "   or scan the code  ->",
            "",
            "2. The setup page opens by itself.",
            &address_line,
            "To come back here later:",
            board::HINT_SETUP[0],
            board::HINT_SETUP[1],
        ],
        &format!("WIFI:T:WPA;S:{AP_SSID};P:{ap_password};;"),
    );
    panel.init()?;
    panel.show(|y, row| instructions.row(y, row))?;
    panel.sleep()?;

    let started = Instant::now();
    while started.elapsed() < TIMEOUT {
        if saved.load(Ordering::Relaxed) {
            // Let the answer reach the browser first.
            FreeRtos::delay_ms(2000);
            unsafe { sys::esp_restart() };
        }
        if let Ok((ssid, password)) = wanted.try_recv() {
            match join(&mut wifi, &ssid, &password) {
                Ok(()) => {
                    // somebody is setting the panel up: any rahmen on this Wi-Fi will do
                    let server = find::server(None).unwrap_or_default();
                    store.lock().unwrap().save(&Settings { ssid, password, server: server.clone() })?;
                    let _ = outcome_tx.send(Some(if server.is_empty() { server } else { format!("{server}{SERVER_PAGE}") }));
                    FreeRtos::delay_ms(2000);
                    unsafe { sys::esp_restart() };
                }
                Err(e) => {
                    log::warn!("setup: {e:#}");
                    let _ = outcome_tx.send(None);
                    // Back to the own Wi-Fi, for another try either way.
                    let _ = wifi.stop();
                    wifi.set_configuration(&access_point)?;
                    wifi.start()?;
                }
            }
        }
        FreeRtos::delay_ms(100);
    }
    log::warn!("setup: nobody came, giving up");
    Ok(())
}

/// Leaves the own Wi-Fi and joins the given one.
fn join(wifi: &mut BlockingWifi<EspWifi<'static>>, ssid: &str, password: &str) -> Result<()> {
    wifi.stop()?;
    wifi.set_configuration(&WifiConfig::Client(ClientConfiguration {
        ssid: ssid.try_into().map_err(|_| anyhow!("Wi-Fi name is too long"))?,
        password: password.try_into().map_err(|_| anyhow!("Wi-Fi password is too long"))?,
        auth_method: if password.is_empty() { AuthMethod::None } else { AuthMethod::WPA2Personal },
        ..Default::default()
    }))?;
    wifi.start()?;
    wifi.connect().context("joining the Wi-Fi")?;
    wifi.wait_netif_up().context("waiting for an address")
}

/// The conversation with the web installer. Answers what it can by itself; a Wi-Fi to join goes
/// to the main loop (`wanted`), whose verdict comes back through `outcome`.
fn serve_serial(serial: UartDriver<'static>, networks: Networks, wanted: Sender<(String, String)>, outcome: Receiver<Option<String>>) {
    let send = |bytes: Vec<u8>| {
        let _ = serial.write(&bytes);
    };
    let mut reader = improv::Reader::default();
    let mut buf = [0u8; 128];
    let mut state = improv::STATE_READY;
    let mut next_url = String::new();
    loop {
        // About 50 ms; the driver counts in ticks of 10 ms.
        let n = serial.read(&mut buf, 5).unwrap_or(0);
        for command in reader.feed(&buf[..n]) {
            match command {
                Command::State => {
                    send(improv::state(state));
                    if state == improv::STATE_PROVISIONED {
                        send(improv::result(improv::CMD_STATE, &[next_url.as_str()]));
                    }
                }
                Command::Info => send(improv::result(improv::CMD_INFO, &["rahmen", ota::build(), "ESP32-S3", board::NAME])),
                Command::Scan => {
                    for n in networks.lock().unwrap().iter() {
                        send(improv::result(improv::CMD_SCAN, &[n.name.as_str(), &n.signal.to_string(), if n.secured { "YES" } else { "NO" }]));
                    }
                    send(improv::result(improv::CMD_SCAN, &[]));
                }
                Command::Wifi { ssid, password } => {
                    if ssid.is_empty() || ssid.len() > MAX_SSID || password.len() > MAX_PASSWORD {
                        send(improv::error(improv::ERROR_INVALID));
                    } else if state == improv::STATE_READY && wanted.send((ssid, password)).is_ok() {
                        state = improv::STATE_PROVISIONING;
                        send(improv::error(improv::ERROR_NONE));
                        send(improv::state(state));
                    }
                }
                Command::Unknown => send(improv::error(improv::ERROR_UNKNOWN_COMMAND)),
                Command::Invalid => send(improv::error(improv::ERROR_INVALID)),
            }
        }
        match outcome.try_recv() {
            Ok(Some(url)) => {
                state = improv::STATE_PROVISIONED;
                next_url = url;
                send(improv::state(state));
                send(improv::result(improv::CMD_WIFI, &[next_url.as_str()]));
            }
            Ok(None) => {
                state = improv::STATE_READY;
                send(improv::error(improv::ERROR_UNABLE_TO_CONNECT));
                send(improv::state(state));
            }
            Err(_) => {}
        }
    }
}

/// A tiny name service for the own Wi-Fi: whatever is asked, the answer is this device.
fn answer_every_name() {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:53") else { return };
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
        if let Some(answer) = name_answer(&buf[..n]) {
            let _ = socket.send_to(&answer, from);
        }
    }
}

/// The DNS answer to a query with one question: an address record pointing here; for any other
/// kind of record an answer without one.
fn name_answer(query: &[u8]) -> Option<Vec<u8>> {
    // header (12 bytes), then the name as length-prefixed labels up to a zero, type and class
    if query.len() < 17 || query[2] & 0x80 != 0 || query[4..6] != [0, 1] {
        return None;
    }
    let mut end = 12;
    while *query.get(end)? != 0 {
        end += 1 + query[end] as usize;
    }
    let question = query.get(12..end + 5)?;
    let wants_address = question[question.len() - 4..] == [0, 1, 0, 1];
    let mut answer = Vec::with_capacity(end + 5 + 16);
    answer.extend_from_slice(&query[..2]);
    // a response, recursion available, no error; one question, one answer or none
    answer.extend_from_slice(&[0x81, 0x80, 0, 1, 0, wants_address as u8, 0, 0, 0, 0]);
    answer.extend_from_slice(question);
    if wants_address {
        // the name from the question, type A, class IN, a minute, four bytes
        answer.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        answer.extend_from_slice(&AP_IP);
    }
    Some(answer)
}

/// The networks around, strongest first. Empty when the scan fails; the name can still be typed.
fn scan(wifi: &mut BlockingWifi<EspWifi<'static>>) -> Vec<Network> {
    let mut found = (|| -> Result<_> {
        wifi.set_configuration(&WifiConfig::Client(ClientConfiguration::default()))?;
        wifi.start()?;
        let found = wifi.scan()?;
        wifi.stop()?;
        Ok(found)
    })()
    .unwrap_or_else(|e| {
        log::warn!("setup: scan failed: {e:#}");
        Vec::new()
    });
    found.sort_by_key(|ap| -(ap.signal_strength as i32));
    let mut networks: Vec<Network> = Vec::new();
    for ap in found {
        let name = ap.ssid.to_string();
        if !name.is_empty() && networks.iter().all(|n| n.name != name) && networks.len() < MAX_NETWORKS {
            networks.push(Network { name, signal: ap.signal_strength, secured: ap.auth_method != Some(AuthMethod::None) });
        }
    }
    networks
}

fn check(s: &Settings) -> Result<(), &'static str> {
    if s.ssid.is_empty() || s.ssid.len() > MAX_SSID {
        return Err("Please enter the name of the Wi-Fi (at most 32 characters).");
    }
    if s.password.len() > MAX_PASSWORD || (!s.password.is_empty() && s.password.len() < 8) {
        return Err("A Wi-Fi password has 8 to 64 characters. Leave it empty for an open Wi-Fi.");
    }
    if !s.server.is_empty() && (!s.server.starts_with("http://") || s.server.len() <= "http://".len() || s.server.len() > MAX_SERVER) {
        return Err("The server address must start with http:// and have at most 120 characters. Leave it empty to let the panel find rahmen.");
    }
    Ok(())
}

/// Splits an `application/x-www-form-urlencoded` body into decoded pairs.
fn parse_form(body: &[u8]) -> Vec<(String, String)> {
    body.split(|b| *b == b'&')
        .filter_map(|pair| {
            let mut parts = pair.splitn(2, |b| *b == b'=');
            Some((decode(parts.next()?), decode(parts.next().unwrap_or_default())))
        })
        .collect()
}

fn decode(raw: &[u8]) -> String {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < raw.len() && hex(raw[i + 1]).is_some() && hex(raw[i + 2]).is_some() => {
                out.push(hex(raw[i + 1]).unwrap() << 4 | hex(raw[i + 2]).unwrap());
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(body: &str) -> String {
    format!(
        "<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'>\
         <title>rahmen setup</title><style>body{{font:17px system-ui,sans-serif;margin:1.2rem;max-width:30rem}}\
         label{{display:block;margin-top:1rem}}input{{font:inherit;width:100%;box-sizing:border-box;padding:.5rem}}\
         label.check{{margin-top:.4rem}}label.check input{{width:auto;margin-right:.4rem}}\
         button{{font:inherit;margin-top:1.5rem;padding:.6rem 1.4rem}}.problem{{color:#b00020}}\
         small{{color:#555}}</style>{body}</html>"
    )
}

/// `keeps_password`: the panel has a password for the Wi-Fi named in `values`, which stays
/// when the field is left empty. It is never sent to the page.
fn form_page(values: &Settings, keeps_password: bool, networks: &[String], problem: Option<&str>) -> String {
    let options: String = networks.iter().map(|n| format!("<option value=\"{}\">", escape(n))).collect();
    let problem = problem.map(|p| format!("<p class=problem role=alert>{}</p>", escape(p))).unwrap_or_default();
    page(&format!(
        "<h1>rahmen setup</h1>{problem}<form method=post action=/save>\
         <label for=ssid>Wi-Fi name</label>\
         <input id=ssid name=ssid list=networks maxlength=32 required autocapitalize=none value=\"{}\">\
         <datalist id=networks>{options}</datalist><small>2.4 GHz only.</small>\
         <label for=password>Wi-Fi password</label>\
         <input id=password name=password type=password maxlength=64 autocomplete=off autocapitalize=none placeholder=\"{}\">\
         <label class=check><input type=checkbox onchange=\"document.getElementById('password').type=this.checked?'text':'password'\">Show the password</label>\
         <label for=server>Server address (optional)</label>\
         <input id=server name=server type=url maxlength=120 placeholder=\"http://192.168.1.30:8765\" value=\"{}\">\
         <small>Where rahmen runs. Leave it empty: the panel finds rahmen on this Wi-Fi by itself.</small>\
         <button>Save and restart</button></form>",
        escape(&values.ssid),
        if keeps_password { "leave empty to keep the stored one" } else { "" },
        escape(&values.server),
    ))
}
