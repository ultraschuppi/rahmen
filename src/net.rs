//! The address under which the frame reaches the server.
//!
//! The frame learns it once, from what the user types as the install address on the frame
//! (`http://<address>:8765/install`). Its requests to /install carry that address in the Host
//! header; the server keeps it (kv `frame.host`) and builds the frame app with it. So a name
//! such as `heimat.fritz.box` works when the frame can resolve it, and the IP when not, without
//! a setting. Until a frame has asked, the server's own LAN IP is used.
//!
//! For the setup page the server suggests names that resolve to itself here (the router's DNS,
//! which the frame uses as well).

use std::net::{IpAddr, ToSocketAddrs, UdpSocket};
use std::sync::RwLock;

use serde_json::{json, Value};

use crate::db::Db;

const KEY: &str = "frame.host";

/// The host (with port) the frame used last, as kept in kv; None = not known yet.
static HOST: RwLock<Option<String>> = RwLock::new(None);

/// Reads the stored address at start.
pub fn load(db: &Db) {
    let h = db.get_kv(KEY).filter(|h| valid_host(h));
    *HOST.write().unwrap_or_else(|e| e.into_inner()) = h;
}

/// The server's IP on the LAN (the interface that leads out).
pub fn local_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?; // no packet is sent; this only picks the outgoing interface
    Some(s.local_addr().ok()?.ip())
}

/// The URL the frame app talks to: the address the frame used, else this server's IP.
pub fn server_url(port: u16) -> Option<String> {
    if let Some(h) = HOST.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(format!("http://{h}"));
    }
    ip_url(port)
}

/// `http://<ip>:<port>`, for developer mode (which takes an IP only) and as the fallback.
pub fn ip_url(port: u16) -> Option<String> {
    local_ip().map(|ip| format!("http://{ip}:{port}"))
}

/// A Host header we can put into the frame app: a name or an IPv4 address, with port.
fn valid_host(h: &str) -> bool {
    let (name, port) = match h.rsplit_once(':') {
        Some((n, p)) => (n, p),
        None => (h, ""),
    };
    !name.is_empty()
        && name.len() <= 253
        && port.chars().all(|c| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !name.starts_with('-')
        && !name.starts_with('.')
}

/// Called with the Host header of a frame's /install request. Returns true when the frame
/// now uses a different address than before (the app must be built again with it).
pub fn note_frame_host(db: &Db, host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    if !valid_host(&host) {
        return false;
    }
    // only an address that leads to this server here: a stray request must not send the
    // frame app elsewhere
    let (name, port) = host.rsplit_once(':').map(|(n, p)| (n, p.parse().unwrap_or(80))).unwrap_or((host.as_str(), 80));
    let me = local_ip();
    let is_me = name.parse::<IpAddr>().ok().map(|ip| Some(ip) == me).unwrap_or_else(|| resolves(name, port, me) == "self");
    if !is_me {
        return false;
    }
    let mut cur = HOST.write().unwrap_or_else(|e| e.into_inner());
    if cur.as_deref() == Some(host.as_str()) {
        return false;
    }
    if db.set_kv(KEY, &host).is_err() {
        return false;
    }
    *cur = Some(host.clone());
    db.event("info", &trh!("The frame reaches this server as {host}; the frame app uses that address", "Der Rahmen erreicht diesen Server als {host}; die Rahmen-App nimmt diese Adresse"), None);
    true
}

/// This computer's name: /etc/hostname on Linux, else the environment.
fn hostname() -> Option<String> {
    let h = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .or_else(|| std::env::var("HOSTNAME").ok())?;
    let h = h.trim().to_ascii_lowercase();
    (!h.is_empty() && valid_host(&h)).then_some(h)
}

/// The local DNS domain the router hands out ("fritz.box", "lan", "home"): resolv.conf's
/// `search` or `domain` line.
fn dns_domain() -> Option<String> {
    let rc = std::fs::read_to_string("/etc/resolv.conf").ok()?;
    rc.lines()
        .filter_map(|l| l.strip_prefix("search ").or_else(|| l.strip_prefix("domain ")))
        .flat_map(|l| l.split_whitespace())
        .map(|d| d.trim_end_matches('.').to_ascii_lowercase())
        .find(|d| !d.is_empty() && d != "local" && !d.ends_with(".ts.net") && valid_host(d))
}

/// What a name resolves to from here: "self" (this server), "other", or "none".
fn resolves(name: &str, port: u16, me: Option<IpAddr>) -> &'static str {
    match (name, port).to_socket_addrs() {
        Ok(addrs) => {
            let addrs: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            if addrs.is_empty() {
                "none"
            } else if me.is_some_and(|me| addrs.contains(&me)) {
                "self"
            } else {
                "other"
            }
        }
        Err(_) => "none",
    }
}

/// Addresses for the setup page, best first: names that lead to this server here, then the IP.
/// `suggested` is the one to type on the frame.
pub fn addresses(port: u16) -> Value {
    let me = local_ip();
    let mut names: Vec<String> = vec![];
    if let Some(h) = hostname() {
        if let Some(d) = dns_domain() {
            names.push(format!("{h}.{d}"));
        }
        names.push(h.clone());
        names.push(format!("{h}.local"));
    }
    let mut list: Vec<Value> = names
        .iter()
        .map(|n| json!({ "host": format!("{n}:{port}"), "kind": "name", "resolves": resolves(n, port, me) }))
        .collect();
    if let Some(ip) = me {
        list.push(json!({ "host": format!("{ip}:{port}"), "kind": "ip", "resolves": "self" }));
    }
    let suggested = list.iter().find(|a| a["resolves"] == "self").map(|a| a["host"].clone()).unwrap_or(Value::Null);
    let current = HOST.read().unwrap_or_else(|e| e.into_inner()).clone();
    json!({ "list": list, "suggested": suggested, "current": current, "ip": me.map(|i| i.to_string()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(valid_host("heimat.fritz.box:8765"));
        assert!(valid_host("192.168.1.30:8765"));
        assert!(valid_host("heimat"));
        assert!(!valid_host("evil.com/x:80"));
        assert!(!valid_host("[::1]:8765"));
        assert!(!valid_host(":8765"));
        assert!(!valid_host("a:b"));
    }
}
