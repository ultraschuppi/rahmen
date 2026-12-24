//! Lets small panels find this server without anybody typing its address.
//!
//! A panel shouts `rahmen?` to everyone on its network (UDP broadcast to port 8765); the server
//! answers `rahmen <port> <version>`, and the panel takes the answer's sender as the address.
//! Must match `firmware/src/find.rs`. Only senders on the home network get an answer, and the
//! answer says nothing a visitor to the web app's sign-in page would not learn.

use std::net::SocketAddr;

/// Panels ask here, whatever port the web app listens on.
pub const PORT: u16 = 8765;
const QUESTION: &[u8] = b"rahmen?";

pub fn answer(http_port: u16) -> String {
    format!("rahmen {http_port} {}", env!("CARGO_PKG_VERSION"))
}

/// Whether this datagram is a panel's question from the home network.
fn asks(datagram: &[u8], from: SocketAddr) -> bool {
    datagram.starts_with(QUESTION) && crate::auth::private(from.ip())
}

/// Answers questions for as long as the server runs. Does nothing when the server only
/// listens on this machine itself.
pub async fn serve(listen: SocketAddr) {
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
    let reply = answer(listen.port());
    let mut buf = [0u8; 64];
    loop {
        if let Ok((n, from)) = socket.recv_from(&mut buf).await {
            if asks(&buf[..n], from) {
                let _ = socket.send_to(reply.as_bytes(), from).await;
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
