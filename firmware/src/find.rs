//! Finds the rahmen server on the network, so nobody has to type its address.
//!
//! The panel shouts `rahmen?` to everyone on the network (UDP broadcast, port 8765); a rahmen
//! server answers `rahmen <port> <version>`, and the answer's sender is where it runs. Must
//! match `src/discover.rs` on the server.
//!
//! A panel that is connected to a server only takes that server: it asks
//! `rahmen? <device id> <random number>` and wants `rahmen <port> <version> <proof>` back, the
//! proof being an HMAC-SHA256 with its token as key over the number and the address the answer
//! comes from. Anything else on the network that answers is ignored.

use std::net::{IpAddr, UdpSocket};
use std::time::Duration;

use esp_idf_svc::sys;
use hmac::{Hmac, Mac};
use sha2::Sha256;

const PORT: u16 = 8765;
const QUESTION: &str = "rahmen?";
const TRIES: usize = 4;

/// Who is asking, when only the own server may answer.
pub struct Known<'a> {
    pub id: &'a str,
    pub token: &'a str,
}

/// The server's address (`http://192.168.1.30:8765`), if one answered within about three
/// seconds. With `known`, only the server that knows this panel's token.
pub fn server(known: Option<&Known>) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_broadcast(true).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(700))).ok()?;
    let number: String = (0..4).map(|_| format!("{:08x}", unsafe { sys::esp_random() })).collect();
    let question = match known {
        Some(k) => format!("{QUESTION} {} {number}", k.id),
        None => QUESTION.to_owned(),
    };
    let mut buf = [0u8; 160];
    for _ in 0..TRIES {
        if let Err(e) = socket.send_to(question.as_bytes(), ("255.255.255.255", PORT)) {
            log::warn!("find: could not ask: {e}");
        }
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            let Some((port, proof)) = answer(&buf[..n]) else { continue };
            if let Some(k) = known {
                if !proven(k.token, &number, from.ip(), port, proof) {
                    log::warn!("find: {} answers but is not my server", from.ip());
                    continue;
                }
            }
            let found = format!("http://{}:{port}", from.ip());
            log::info!("find: rahmen answers at {found}");
            return Some(found);
        }
    }
    log::info!("find: no rahmen server answered");
    None
}

/// Port and proof (empty when there is none) out of `rahmen <port> <version> [<proof>]`.
fn answer(datagram: &[u8]) -> Option<(u16, &str)> {
    let text = core::str::from_utf8(datagram).ok()?;
    let mut words = text.split_whitespace();
    (words.next()? == "rahmen").then_some(())?;
    let port = words.next()?.parse().ok().filter(|p| *p != 0)?;
    Some((port, words.nth(1).unwrap_or("")))
}

/// Whether `proof` (hex) is what the server at `ip`:`port` that knows the token answers to
/// this number. Must match `proof` in the server's `src/discover.rs`.
fn proven(token: &str, number: &str, ip: IpAddr, port: u16, proof: &str) -> bool {
    let Some(given) = unhex(proof) else { return false };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(token.as_bytes()) else { return false };
    mac.update(format!("rahmen-discover\n{number}\n{ip}:{port}").as_bytes());
    // compares without giving away where it differs
    mac.verify_slice(&given).is_ok()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() != 64 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}
