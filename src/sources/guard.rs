//! Fetching addresses that somebody typed or sent (calendar subscriptions, webcam stills, the
//! WebUntis server, an MCP client's description), so that they cannot lead the server into the
//! home network.
//!
//! The rule goes by the address as it was entered, never by what its name resolves to (that is
//! what DNS rebinding controls): a public name may only reach public addresses, a home name or
//! address (`nas`, `nas.fritz.box`, `192.168.1.5`) also the home network, only `localhost`
//! the server itself. The check sits in the resolver: a name is looked up once, the addresses
//! the fetch may not reach are dropped, and ureq connects to exactly the rest. ureq resolves
//! every redirect through the same resolver, so every hop is checked as well.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// How far a fetch may reach. Ordered: each level includes the ones before.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Reach {
    Public,
    Home,
    Loopback,
}

/// Names that only mean something in a home network. Not `.ts.net`: anybody can serve the
/// internet under a name of their own tailnet (Funnel). `.fritz.box` rests on AVM holding it.
const HOME_SUFFIXES: [&str; 6] = [".local", ".lan", ".home", ".home.arpa", ".internal", ".fritz.box"];

/// The host of an address without brackets, port or user.
fn bare_host(url: &str) -> String {
    let host = super::host_of(url);
    let host = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(host, |(h, _)| h)
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// How far a fetch of the address as entered may reach.
pub fn reach_of(url: &str) -> Reach {
    let host = bare_host(url);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return class(ip);
    }
    if host == "localhost" || host.ends_with(".localhost") {
        Reach::Loopback
    } else if !host.contains('.') || HOME_SUFFIXES.iter().any(|s| host.ends_with(s)) {
        Reach::Home
    } else {
        Reach::Public
    }
}

/// Which reach an address needs.
pub fn class(ip: IpAddr) -> Reach {
    match ip {
        IpAddr::V4(v4) => class4(v4),
        IpAddr::V6(v6) => class6(v6),
    }
}

fn class4(ip: Ipv4Addr) -> Reach {
    let [a, b, c, _] = ip.octets();
    if ip.is_loopback() || a == 0 {
        Reach::Loopback
    } else if ip.is_private()
        || ip.is_link_local()
        || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT, also Tailscale
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19)) // benchmarking, used inside some networks
        || a >= 224 // multicast, reserved, broadcast
    {
        Reach::Home
    } else {
        Reach::Public
    }
}

fn class6(ip: Ipv6Addr) -> Reach {
    let s = ip.segments();
    if ip.is_loopback() || ip.is_unspecified() {
        return Reach::Loopback;
    }
    // IPv4 inside IPv6: mapped, compatible, NAT64, 6to4
    if let Some(v4) = ip.to_ipv4_mapped() {
        return class4(v4);
    }
    if s[..6] == [0; 6] || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        return class4(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
    }
    // Teredo hides its IPv4, a local NAT64 prefix leads into the network it serves
    if (s[0], s[1]) == (0x2001, 0) || s[..3] == [0x64, 0xff9b, 1] {
        return Reach::Home;
    }
    if s[0] == 0x2002 {
        return class4(Ipv4Addr::new((s[1] >> 8) as u8, s[1] as u8, (s[2] >> 8) as u8, s[2] as u8));
    }
    let home = (s[0] & 0xfe00) == 0xfc00 // unique local
        || (s[0] & 0xffc0) == 0xfe80 // link-local
        || (s[0] & 0xffc0) == 0xfec0 // site-local (old)
        || (s[0] & 0xff00) == 0xff00; // multicast
    if home { Reach::Home } else { Reach::Public }
}

/// The server's own global IPv6 address: the one it would send from. No packet goes out.
fn own_v6() -> Option<Ipv6Addr> {
    let s = std::net::UdpSocket::bind("[::]:0").ok()?;
    s.connect("[2001:4860:4860::8888]:53").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V6(v6) if class6(v6) == Reach::Public => Some(v6),
        _ => None,
    }
}

/// Like `class`, and with IPv6 every device at home has a global address in the household's
/// prefix: the server's own /56 (what a Fritz!Box gets from the provider) counts as home, the
/// server's own address as itself.
fn class_here(ip: IpAddr) -> Reach {
    match (class(ip), ip) {
        (Reach::Public, IpAddr::V6(v6)) => match own_v6() {
            Some(me) if me == v6 => Reach::Loopback,
            Some(me) if same_56(me, v6) => Reach::Home,
            _ => Reach::Public,
        },
        (c, _) => c,
    }
}

fn same_56(a: Ipv6Addr, b: Ipv6Addr) -> bool {
    let (a, b) = (a.octets(), b.octets());
    a[..7] == b[..7]
}

pub(crate) type Lookup = fn(&str) -> std::io::Result<Vec<SocketAddr>>;

/// The resolver that drops addresses beyond the reach.
#[derive(Debug)]
struct Guard {
    reach: Reach,
    /// For tests: a name lookup other than the system's, and another class of addresses.
    lookup: Option<Lookup>,
    class: fn(IpAddr) -> Reach,
}

#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

impl Resolver for Guard {
    fn resolve(&self, uri: &ureq::http::Uri, config: &ureq::config::Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found: Vec<SocketAddr> = match self.lookup {
            None => DefaultResolver::default().resolve(uri, config, timeout)?.iter().copied().collect(),
            Some(lookup) => {
                let authority = uri.authority().ok_or(ureq::Error::HostNotFound)?;
                let scheme = uri.scheme().ok_or(ureq::Error::HostNotFound)?;
                let at = DefaultResolver::host_and_port(scheme, authority).ok_or(ureq::Error::HostNotFound)?;
                let host = authority.host().trim_start_matches('[').trim_end_matches(']');
                let port = at.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(80);
                match host.parse::<IpAddr>() {
                    Ok(ip) => vec![SocketAddr::new(ip, port)],
                    Err(_) => lookup(&at)?,
                }
            }
        };
        // a hop may narrow the reach, never widen it: a home address that sends on to a public
        // name gets public reach for that name
        let reach = self.reach.min(reach_of(&uri.to_string()));
        let mut out = self.empty();
        for a in found.iter().filter(|a| (self.class)(a.ip()) <= reach) {
            let _ = out.try_push(*a);
        }
        if out.is_empty() {
            if found.is_empty() {
                return Err(ureq::Error::HostNotFound);
            }
            let host = uri.host().unwrap_or_default().to_string();
            let msg = match reach {
                Reach::Public => tr!(
                    "{host} leads into the home network, which an internet address may not do. For a device at home, enter its IP address or its .local or .fritz.box name.",
                    "{host} führt ins Heimnetz, was eine Internetadresse nicht darf. Für ein Gerät zu Hause seine IP-Adresse oder seinen .local- oder .fritz.box-Namen eintragen."
                ),
                _ => tr!("{host} leads to the server itself, which this address may not do.", "{host} führt zum Server selbst, was diese Adresse nicht darf."),
            };
            return Err(ureq::Error::Other(Box::new(Refused(msg))));
        }
        Ok(out)
    }
}

/// The agent for one address as entered: like `sources::agent`, without a proxy (the resolver
/// would check the proxy instead of the target) and with the guard.
pub fn agent_for(url: &str, redirects: u32) -> ureq::Agent {
    with_guard(Guard { reach: reach_of(url), lookup: None, class: class_here }, redirects, 25)
}

/// For callers that follow redirects themselves (`registry::Client`): none here, and every
/// connection within `reach`, checked on the addresses the name resolves to.
pub fn agent_at(reach: Reach, timeout_s: u64) -> ureq::Agent {
    with_guard(Guard { reach, lookup: None, class: class_here }, 0, timeout_s)
}

/// `agent_at` with another name lookup and class of addresses, for tests elsewhere.
#[cfg(test)]
pub(crate) fn agent_test(reach: Reach, lookup: Lookup, class: fn(IpAddr) -> Reach) -> ureq::Agent {
    with_guard(Guard { reach, lookup: Some(lookup), class }, 0, 5)
}

/// The agent for an address from outside: public addresses only, whatever its name.
pub fn agent_public(redirects: u32, timeout_s: u64) -> ureq::Agent {
    with_guard(Guard { reach: Reach::Public, lookup: None, class: class_here }, redirects, timeout_s)
}

fn with_guard(guard: Guard, redirects: u32, timeout_s: u64) -> ureq::Agent {
    let config = ureq::config::Config::builder()
        .timeout_global(Some(std::time::Duration::from_secs(timeout_s)))
        .http_status_as_error(false)
        .max_redirects(redirects)
        .max_redirects_will_error(redirects > 0)
        .proxy(None)
        .user_agent(concat!("rahmen/", env!("CARGO_PKG_VERSION")))
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), guard)
}

/// The refusal's own words when an error is one, else the error as ureq words it.
pub fn explain(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Other(inner) => inner.to_string(),
        // ureq's own words carry the whole address, which may hold a secret
        ureq::Error::BadUri(_) => tr!("not a valid address", "keine gültige Adresse"),
        e => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classes() {
        for (a, r) in [
            ("8.8.8.8", Reach::Public),
            ("172.32.0.1", Reach::Public),
            ("100.63.0.1", Reach::Public),
            ("192.168.1.30", Reach::Home),
            ("10.1.2.3", Reach::Home),
            ("172.20.0.1", Reach::Home),
            ("169.254.169.254", Reach::Home),
            ("100.100.1.1", Reach::Home),
            ("255.255.255.255", Reach::Home),
            ("127.0.0.1", Reach::Loopback),
            ("0.0.0.0", Reach::Loopback),
            ("2a00:1450:4001::1", Reach::Public),
            ("::1", Reach::Loopback),
            ("::", Reach::Loopback),
            ("fe80::1", Reach::Home),
            ("fd12:3456::1", Reach::Home),
            ("ff02::1", Reach::Home),
            ("::ffff:127.0.0.1", Reach::Loopback),
            ("::ffff:192.168.1.1", Reach::Home),
            ("::ffff:8.8.8.8", Reach::Public),
            ("::127.0.0.1", Reach::Loopback),
            ("64:ff9b::a00:1", Reach::Home),
            ("2002:c0a8:0101::1", Reach::Home),
            ("2001:0:4136:e378::1", Reach::Home),
            ("64:ff9b:1::a00:1", Reach::Home),
        ] {
            assert_eq!(class(ip(a)), r, "{a}");
        }
    }

    #[test]
    fn reach_goes_by_the_entered_name() {
        for (u, r) in [
            ("https://calendar.google.com/calendar/ical/x/basic.ics", Reach::Public),
            ("https://8.8.8.8/x", Reach::Public),
            ("http://nas:5000/cal.ics", Reach::Home),
            ("http://nas.fritz.box/cal.ics", Reach::Home),
            ("http://Cam.Local./snap.jpg", Reach::Home),
            ("http://cal.someone.ts.net/x", Reach::Public),
            ("http://192.168.1.50:8080/snap.jpg", Reach::Home),
            ("http://[fd00::5]:80/snap.jpg", Reach::Home),
            ("http://user:pw@192.168.1.50/snap.jpg", Reach::Home),
            ("http://localhost:8765/x", Reach::Loopback),
            ("http://[::1]/x", Reach::Loopback),
            ("http://127.0.0.1.nip.io/x", Reach::Public),
        ] {
            assert_eq!(reach_of(u), r, "{u}");
        }
    }

    /// A one-request HTTP server on 127.0.0.1 that answers with `answer`.
    fn serve(answer: String) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(answer.as_bytes());
            }
        });
        port
    }

    fn ok_answer() -> String {
        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok".into()
    }

    /// Every name is 127.0.0.1, as a rebinding name would be.
    fn to_loopback(at: &str) -> std::io::Result<Vec<SocketAddr>> {
        let port = at.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(80);
        Ok(vec![SocketAddr::new(ip("127.0.0.1"), port)])
    }

    /// For the redirect tests 127.0.0.1 counts as public and 127.0.0.2 as home.
    fn test_class(a: IpAddr) -> Reach {
        if a == ip("127.0.0.1") { Reach::Public } else { class(a).max(Reach::Home) }
    }

    fn get(guard: Guard, url: &str) -> Result<String, String> {
        let agent = with_guard(guard, 4, 5);
        match agent.get(url).call() {
            Ok(mut r) => Ok(r.body_mut().read_to_string().unwrap_or_default()),
            Err(e) => Err(explain(&e)),
        }
    }

    #[test]
    fn a_public_name_that_resolves_to_loopback_is_refused() {
        let port = serve(ok_answer());
        let url = format!("http://calendar.example.com:{port}/x.ics");
        let e = get(Guard { reach: reach_of(&url), lookup: Some(to_loopback), class }, &url).unwrap_err();
        assert!(e.contains("calendar.example.com"), "{e}");
        // the same server entered by a home name is fine
        let url = format!("http://cal.fritz.box:{port}/x.ics");
        assert!(get(Guard { reach: reach_of(&url), lookup: Some(to_loopback), class }, &url).unwrap_err().contains("server itself"));
        let url = format!("http://localhost:{port}/x.ics");
        assert_eq!(get(Guard { reach: reach_of(&url), lookup: Some(to_loopback), class }, &url).unwrap(), "ok");
    }

    #[test]
    fn a_redirect_into_the_home_network_is_refused() {
        let target = serve(ok_answer());
        let port = serve(format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.2:{target}/inside\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        let url = format!("http://calendar.example.com:{port}/x.ics");
        let e = get(Guard { reach: Reach::Public, lookup: Some(to_loopback), class: test_class }, &url).unwrap_err();
        assert!(e.contains("127.0.0.2"), "{e}");
    }

    #[test]
    fn a_redirect_within_reach_is_followed() {
        let target = serve(ok_answer());
        let port = serve(format!("HTTP/1.1 302 Found\r\nLocation: http://other.example.com:{target}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        let url = format!("http://calendar.example.com:{port}/x.ics");
        assert_eq!(get(Guard { reach: Reach::Public, lookup: Some(to_loopback), class: test_class }, &url).unwrap(), "ok");
    }

    #[test]
    fn a_home_address_cannot_hand_on_to_a_public_name_that_points_home() {
        let target = serve(ok_answer());
        let port = serve(format!("HTTP/1.1 302 Found\r\nLocation: http://evil.example.com:{target}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"));
        // 127.0.0.1 stands for a device at home here
        let class_home = |a: IpAddr| if a == ip("127.0.0.1") { Reach::Home } else { class(a) };
        let url = format!("http://nas.fritz.box:{port}/cal.ics");
        let e = get(Guard { reach: reach_of(&url), lookup: Some(to_loopback), class: class_home }, &url).unwrap_err();
        assert!(e.contains("evil.example.com"), "{e}");
    }

    #[test]
    fn the_households_ipv6_prefix_is_home() {
        let me: Ipv6Addr = "2a02:8070:1234:5600::10".parse().unwrap();
        assert!(same_56(me, "2a02:8070:1234:56ff::1".parse().unwrap()));
        assert!(!same_56(me, "2a02:8070:1234:5700::1".parse().unwrap()));
    }

    #[test]
    fn a_home_address_reaches_home() {
        let port = serve(ok_answer());
        let url = format!("http://127.0.0.1:{port}/snap.jpg");
        // as if 127.0.0.1 were a camera at home, entered by its address
        let class_home = |a: IpAddr| if a == ip("127.0.0.1") { Reach::Home } else { class(a) };
        assert_eq!(get(Guard { reach: Reach::Home, lookup: None, class: class_home }, &url).unwrap(), "ok");
    }
}

#[cfg(test)]
mod live_tests {
    /// `cargo test live_guard -- --ignored --nocapture`: real HTTPS through the guard, one fetch
    /// with ureq following redirects and one with the sources' Client's own hops.
    #[test]
    #[ignore]
    fn live_guard() {
        let body = super::super::registry::Client::link("https://openholidaysapi.org/Countries").read("https://openholidaysapi.org/Countries").unwrap();
        assert!(body.contains("isoCode"));
        let page = super::super::registry::Client::fixed(super::super::ski::HOSTS).read("https://www.bergfex.at/soelden/schneebericht/").unwrap();
        assert!(page.contains("<dt"));
        let e = super::super::registry::Client::link("http://127.0.0.1.nip.io:9/").read("http://127.0.0.1.nip.io:9/").unwrap_err().to_string();
        println!("refused: {e}");
        assert!(e.contains("127.0.0.1.nip.io"));
    }
}
