//! Finds the rahmen server on the network, so nobody has to type its address.
//!
//! The panel shouts `rahmen?` to everyone on the network (UDP broadcast, port 8765); a rahmen
//! server answers `rahmen <port> <version>`, and the answer's sender is where it runs. Must
//! match `src/discover.rs` on the server.

use std::net::UdpSocket;
use std::time::Duration;

const PORT: u16 = 8765;
const QUESTION: &[u8] = b"rahmen?";
const TRIES: usize = 4;

/// The server's address (`http://192.168.1.30:8765`), if one answered within about three seconds.
pub fn server() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.set_broadcast(true).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(700))).ok()?;
    let mut buf = [0u8; 64];
    for _ in 0..TRIES {
        if let Err(e) = socket.send_to(QUESTION, ("255.255.255.255", PORT)) {
            log::warn!("find: could not ask: {e}");
        }
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            if let Some(port) = answer(&buf[..n]) {
                let found = format!("http://{}:{port}", from.ip());
                log::info!("find: rahmen answers at {found}");
                return Some(found);
            }
        }
    }
    log::info!("find: no rahmen server answered");
    None
}

/// The port out of `rahmen <port> <version>`.
fn answer(datagram: &[u8]) -> Option<u16> {
    let text = core::str::from_utf8(datagram).ok()?;
    let mut words = text.split_whitespace();
    (words.next()? == "rahmen").then_some(())?;
    words.next()?.parse().ok().filter(|p| *p != 0)
}
