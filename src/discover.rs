//! Lets small panels find this server without anybody typing its address.
//!
//! A panel shouts `rahmen?` to everyone on its network (UDP broadcast to port 8765); the server
//! answers `rahmen <port> <version>`, and the panel takes the answer's sender as the address.
//! Must match `firmware/src/find.rs`. Only senders on the home network get an answer, and the
//! answer says nothing a visitor to the web app's sign-in page would not learn.
//!
//! A panel that is connected asks `rahmen? <device id> <random number>` and wants proof that
//! the answer comes from its own server: `rahmen <port> <version> <proof>`, the proof being
//! an HMAC-SHA256 with the panel's token as key over the number and the address the answer
//! comes from ([`proof`]). Anything else on the network cannot give it, because a small
//! panel's token is handed out only once (`device.rs`). The address is part of it so that an
//! answer passed on by another device is worth nothing: the panel checks it against the
//! sender it sees.

use std::net::{IpAddr, SocketAddr};

use hmac::{Hmac, Mac};
use sha2::Sha256;

/// Panels ask here, whatever port the web app listens on.
pub const PORT: u16 = 8765;
const QUESTION: &[u8] = b"rahmen?";

pub fn answer(http_port: u16) -> String {
    format!("rahmen {http_port} {}", env!("CARGO_PKG_VERSION"))
}

/// Whether this datagram is a panel's question from the home network.
fn asks(datagram: &[u8], from: SocketAddr) -> bool {
    datagram.starts_with(QUESTION) && crate::auth::private(from.ip().to_canonical())
}

/// Device id and random number of a question that wants proof.
fn wants_proof(datagram: &[u8]) -> Option<(&str, &str)> {
    let mut words = std::str::from_utf8(datagram).ok()?.split_whitespace().skip(1);
    let (id, number) = (words.next()?, words.next()?);
    let plain = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (plain(id, 32) && plain(number, 64) && number.len() >= 16).then_some((id, number))
}

/// What only the panel and its server can compute: the server at `ip`:`port` answers the
/// question with this random number. As lowercase hex.
pub fn proof(token: &str, number: &str, ip: IpAddr, port: u16) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("any key length works");
    mac.update(format!("rahmen-discover\n{number}\n{ip}:{port}").as_bytes());
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// The address of this machine that an answer to `to` comes from.
fn own_address(to: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = if to.is_ipv6() { "[::]:0".parse().ok()? } else { "0.0.0.0:0".parse().ok()? };
    let socket = std::net::UdpSocket::bind(any).ok()?;
    socket.connect(to).ok()?;
    // as the panel writes it: an IPv4 address also when this server listens on [::]
    Some(socket.local_addr().ok()?.ip().to_canonical())
}

/// The answer to a question, with proof where it was asked for and can be given.
fn reply(st: &crate::AppState, datagram: &[u8], from: SocketAddr, http_port: u16) -> String {
    let plain = answer(http_port);
    let proof = wants_proof(datagram).and_then(|(id, number)| {
        // a picture address holds a hash and never asks: no proof for it (#43)
        let token = st.db.device(id).filter(|d| d.approved && crate::panels::picture(d.kind.as_deref()).is_none()).and_then(|d| d.token).filter(|t| !t.is_empty())?;
        Some(proof(&token, number, own_address(from)?, http_port))
    });
    match proof {
        Some(proof) => format!("{plain} {proof}"),
        None => plain,
    }
}

/// Answers questions for as long as the server runs. Does nothing when the server only
/// listens on this machine itself.
pub async fn serve(listen: SocketAddr, st: crate::Shared) {
    if listen.ip().is_loopback() {
        return;
    }
    // On every address: a socket bound to one address does not get broadcasts.
    let any: std::net::IpAddr = if listen.is_ipv6() { std::net::Ipv6Addr::UNSPECIFIED.into() } else { std::net::Ipv4Addr::UNSPECIFIED.into() };
    let socket = match tokio::net::UdpSocket::bind((any, PORT)).await {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("panels cannot find this server by themselves (UDP port {PORT}: {e}); enter its address in their setup");
            return;
        }
    };
    let mut buf = [0u8; 160];
    loop {
        if let Ok((n, from)) = socket.recv_from(&mut buf).await {
            if asks(&buf[..n], from) {
                let (st, question) = (st.clone(), buf[..n].to_vec());
                let port = listen.port();
                if let Ok(reply) = tokio::task::spawn_blocking(move || reply(&st, &question, from, port)).await {
                    let _ = socket.send_to(reply.as_bytes(), from).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_home_network_gets_an_answer() {
        assert!(asks(b"rahmen?", "192.168.1.40:50000".parse().unwrap()));
        assert!(asks(b"rahmen? e1002", "10.0.0.7:1".parse().unwrap()));
        assert!(!asks(b"rahmen?", "8.8.8.8:53".parse().unwrap()));
        assert!(!asks(b"hello", "192.168.1.40:50000".parse().unwrap()));
        assert_eq!(answer(8765), format!("rahmen 8765 {}", env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn proof_is_asked_for_and_bound_to_number_and_address() {
        assert_eq!(wants_proof(b"rahmen?"), None);
        assert_eq!(wants_proof(b"rahmen? e1002_ddeeff short"), None);
        assert_eq!(wants_proof(b"rahmen? e1002_ddeeff 0123456789abcdef0123456789abcdef"), Some(("e1002_ddeeff", "0123456789abcdef0123456789abcdef")));
        assert_eq!(wants_proof(b"rahmen? bad/id 0123456789abcdef"), None);
        let ip: IpAddr = "192.168.1.30".parse().unwrap();
        let p = proof("token", "0123456789abcdef", ip, 8765);
        // HMAC-SHA256, fixed so that the firmware's side can be checked against it
        assert_eq!(p, "fcbacbae419f11a81beb363a8fc775c603b9675f8a0b8f410a755d428ee5c53f");
        assert_ne!(p, proof("other", "0123456789abcdef", ip, 8765));
        assert_ne!(p, proof("token", "0123456789abcdee", ip, 8765));
        assert_ne!(p, proof("token", "0123456789abcdef", "192.168.1.31".parse().unwrap(), 8765));
        assert_ne!(p, proof("token", "0123456789abcdef", ip, 8766));
    }

    /// A picture address holds a hash and never asks: the server proves nothing for it.
    #[test]
    fn a_picture_address_gets_no_proof() {
        let dir = std::env::temp_dir().join(format!("rahmen-disc-{}", rand::random::<u64>()));
        let paths = crate::library::Paths::new(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("rahmen.db")).unwrap();
        let st = crate::AppState { db, paths, port: 8765, auth: Default::default() };
        let (d, _) = crate::picture::add(&st.db, "picture_bw_800x480", "").unwrap();
        let q = format!("rahmen? {} 0123456789abcdef0123456789abcdef", d.device_id);
        assert_eq!(reply(&st, q.as_bytes(), "127.0.0.1:5000".parse().unwrap(), 8765), answer(8765));
    }

    #[tokio::test]
    async fn a_panel_finds_the_server() {
        // the real exchange on this machine, on a free port instead of the well-known one
        let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let (n, from) = server.recv_from(&mut buf).await.unwrap();
            if asks(&buf[..n], from) {
                server.send_to(answer(8765).as_bytes(), from).await.unwrap();
            }
        });
        let panel = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        panel.send_to(b"rahmen?", at).await.unwrap();
        let mut buf = [0u8; 64];
        let (n, from) = tokio::time::timeout(std::time::Duration::from_secs(5), panel.recv_from(&mut buf)).await.unwrap().unwrap();
        assert_eq!(from, at);
        assert!(std::str::from_utf8(&buf[..n]).unwrap().starts_with("rahmen 8765 "));
    }
}
