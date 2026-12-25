//! What Tailscale on this machine says, read only: is it there, is it signed in, does it hand
//! this server on to the tailnet (Serve) or to the internet (Funnel). The web app turns it
//! into the checklist under Settings › Access. Nothing here changes Tailscale.

use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};

/// How long the command line tool may take to answer.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(5);

/// Where the command line tool lives when it is not on the PATH (Windows, Synology, macOS).
const EXES: [&str; 4] = [
    "tailscale",
    r"C:\Program Files\Tailscale\tailscale.exe",
    "/var/packages/Tailscale/target/bin/tailscale",
    "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
];

/// An answer of the command line tool.
pub enum Asked {
    /// no tool on this machine
    Missing,
    /// there is one, but it gave no JSON (its service is not running, or it may not be asked)
    Silent,
    Json(Value),
}

pub fn ask(args: &[&str]) -> Asked {
    let mut found = false;
    for exe in EXES {
        let Ok(mut child) = Command::new(exe).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { continue };
        found = true;
        // read beside the wait: a long peer list fills the pipe, and a hung service must
        // not keep the page waiting
        let (tx, rx) = std::sync::mpsc::channel();
        if let Some(mut pipe) = child.stdout.take() {
            std::thread::spawn(move || {
                let mut buf = vec![];
                let _ = pipe.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
        }
        let out = rx.recv_timeout(PATIENCE);
        if out.is_err() {
            let _ = child.kill();
        }
        let _ = child.wait();
        if let Some(v) = out.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            return Asked::Json(v);
        }
    }
    if found {
        Asked::Silent
    } else {
        Asked::Missing
    }
}

/// How far the way from outside is built; the web app words each step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Tailscale is not installed
    Missing,
    /// installed, but its service does not answer
    Daemon,
    /// nobody has signed in on this machine
    Login,
    /// signed in, waiting for the tailnet's admin to approve the machine
    Approval,
    /// signed in and switched off
    Stopped,
    /// running, but this server is not handed on
    Closed,
    /// handed on to the devices of the tailnet (Serve)
    Tailnet,
    /// handed on to the internet (Funnel)
    Open,
}

impl Step {
    pub fn key(self) -> &'static str {
        match self {
            Step::Missing => "missing",
            Step::Daemon => "daemon",
            Step::Login => "login",
            Step::Approval => "approval",
            Step::Stopped => "stopped",
            Step::Closed => "closed",
            Step::Tailnet => "tailnet",
            Step::Open => "open",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Outside {
    pub step: Step,
    /// this machine's name in the tailnet
    pub host: Option<String>,
    /// the HTTPS address that leads to this server
    pub url: Option<String>,
    /// Tailscale runs, but would not say what it hands on: `Closed` is a guess
    pub unsure: bool,
}

/// Asks Tailscale about the server on `port`.
pub fn look(port: u16) -> Outside {
    let status = ask(&["status", "--json"]);
    let serve = match status {
        Asked::Json(_) => ask(&["serve", "status", "--json"]),
        _ => Asked::Silent,
    };
    judge(&status, &serve, port)
}

pub fn judge(status: &Asked, serve: &Asked, port: u16) -> Outside {
    let at = |step| Outside { step, host: None, url: None, unsure: false };
    let v = match status {
        Asked::Missing => return at(Step::Missing),
        Asked::Silent => return at(Step::Daemon),
        Asked::Json(v) => v,
    };
    match v["BackendState"].as_str().unwrap_or("") {
        "Running" => {}
        "NeedsLogin" => return at(Step::Login),
        "NeedsMachineAuth" => return at(Step::Approval),
        "Stopped" => return at(Step::Stopped),
        _ => return at(Step::Daemon),
    }
    let host = v["Self"]["DNSName"].as_str().map(|s| s.trim_end_matches('.').to_string()).filter(|s| !s.is_empty());
    let Asked::Json(cfg) = serve else {
        return Outside { step: Step::Closed, host, url: None, unsure: true };
    };
    let mut ways = served(cfg, port);
    // the internet before the tailnet, the usual port before the others
    ways.sort_by_key(|(at, funnel)| (!funnel, !at.ends_with(":443")));
    match ways.first() {
        Some((at, funnel)) => Outside {
            step: if *funnel { Step::Open } else { Step::Tailnet },
            host,
            url: Some(format!("https://{}", at.strip_suffix(":443").unwrap_or(at))),
            unsure: false,
        },
        None => Outside { step: Step::Closed, host, url: None, unsure: false },
    }
}

/// Where a serve config hands `port` of this machine on: ("name:port", open to the internet).
/// `tailscale funnel` without `--bg` keeps its config under `Foreground`.
fn served(cfg: &Value, port: u16) -> Vec<(String, bool)> {
    let mut out = vec![];
    let nested = cfg["Foreground"].as_object().into_iter().flat_map(|m| m.values());
    for c in std::iter::once(cfg).chain(nested) {
        let Some(web) = c["Web"].as_object() else { continue };
        for (at, site) in web {
            // only the whole address: the web app does not work below a path
            let here = site["Handlers"]["/"]["Proxy"].as_str().is_some_and(|p| leads_here(p, port));
            if here {
                out.push((at.clone(), c["AllowFunnel"][at.as_str()] == true));
            }
        }
    }
    out
}

/// A proxy target such as `http://127.0.0.1:8765` that is this machine's `port`.
fn leads_here(proxy: &str, port: u16) -> bool {
    let rest = proxy.split_once("://").map(|(_, r)| r).unwrap_or(proxy);
    let rest = rest.split('/').next().unwrap_or("");
    let Some((host, p)) = rest.rsplit_once(':') else { return false };
    p.parse() == Ok(port) && ["127.0.0.1", "localhost", "[::1]"].contains(&host)
}

/// Opens the address from this machine: does it lead to this server, as a request from
/// outside? Says nothing about the way from the internet to Tailscale; a phone on mobile
/// data tests that.
pub fn reaches(url: &str) -> Result<(), String> {
    let agent: ureq::Agent = ureq::config::Config::builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .http_status_as_error(false)
        .user_agent(concat!("rahmen/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent();
    let mut resp = agent.get(format!("{url}/api/auth")).call().map_err(|e| e.to_string())?;
    let status = resp.status().as_u16();
    let body: Value = resp.body_mut().read_json().unwrap_or(Value::Null);
    // this server's own answer, and it took the request for one from outside
    if status == 200 && body["lan"] == false && body.get("signed_in").is_some() {
        Ok(())
    } else {
        Err(format!("HTTP {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn running() -> Asked {
        Asked::Json(json!({ "BackendState": "Running", "Self": { "DNSName": "pi.tail1.ts.net." } }))
    }
    fn serve(funnel: bool, at: &str, proxy: &str) -> Value {
        let mut c = json!({ "TCP": { "443": { "HTTPS": true } }, "Web": { at: { "Handlers": { "/": { "Proxy": proxy } } } } });
        if funnel {
            c["AllowFunnel"] = json!({ at: true });
        }
        c
    }

    #[test]
    fn before_it_runs() {
        let none = Asked::Silent;
        assert_eq!(judge(&Asked::Missing, &none, 8765).step, Step::Missing);
        assert_eq!(judge(&Asked::Silent, &none, 8765).step, Step::Daemon);
        for (state, step) in [("NeedsLogin", Step::Login), ("NeedsMachineAuth", Step::Approval), ("Stopped", Step::Stopped), ("Starting", Step::Daemon)] {
            let o = judge(&Asked::Json(json!({ "BackendState": state, "Self": { "DNSName": "pi.tail1.ts.net." } })), &none, 8765);
            assert_eq!((o.step, o.host), (step, None), "{state}");
        }
    }

    #[test]
    fn what_is_handed_on() {
        let o = judge(&running(), &Asked::Json(json!({})), 8765);
        assert_eq!((o.step, o.host.as_deref(), o.unsure), (Step::Closed, Some("pi.tail1.ts.net"), false));
        // Tailscale would not say: a guess
        assert!(judge(&running(), &Asked::Silent, 8765).unsure);

        let o = judge(&running(), &Asked::Json(serve(true, "pi.tail1.ts.net:443", "http://127.0.0.1:8765")), 8765);
        assert_eq!((o.step, o.url.as_deref()), (Step::Open, Some("https://pi.tail1.ts.net")));
        let o = judge(&running(), &Asked::Json(serve(false, "pi.tail1.ts.net:443", "http://localhost:8765")), 8765);
        assert_eq!((o.step, o.url.as_deref()), (Step::Tailnet, Some("https://pi.tail1.ts.net")));
        // another program's Funnel is not ours, nor is another machine's port
        assert_eq!(judge(&running(), &Asked::Json(serve(true, "pi.tail1.ts.net:443", "http://127.0.0.1:8780")), 8765).step, Step::Closed);
        assert_eq!(judge(&running(), &Asked::Json(serve(true, "pi.tail1.ts.net:443", "http://192.168.1.5:8765")), 8765).step, Step::Closed);
    }

    #[test]
    fn several_ways() {
        // Serve on 443 and Funnel on 8443: the open one counts, with its port
        let mut c = serve(false, "pi.tail1.ts.net:443", "http://127.0.0.1:8765");
        c["Web"]["pi.tail1.ts.net:8443"] = json!({ "Handlers": { "/": { "Proxy": "http://127.0.0.1:8765" } } });
        c["AllowFunnel"] = json!({ "pi.tail1.ts.net:8443": true });
        let o = judge(&running(), &Asked::Json(c), 8765);
        assert_eq!((o.step, o.url.as_deref()), (Step::Open, Some("https://pi.tail1.ts.net:8443")));
        // handed on below a path only: the address itself does not lead here
        let c = json!({ "Web": { "pi.tail1.ts.net:443": { "Handlers": { "/rahmen": { "Proxy": "http://127.0.0.1:8765" } } } }, "AllowFunnel": { "pi.tail1.ts.net:443": true } });
        assert_eq!(judge(&running(), &Asked::Json(c), 8765).step, Step::Closed);
        // started without --bg
        let c = json!({ "Foreground": { "abc": serve(true, "pi.tail1.ts.net:443", "http://127.0.0.1:8765") } });
        assert_eq!(judge(&running(), &Asked::Json(c), 8765).step, Step::Open);
    }
}
