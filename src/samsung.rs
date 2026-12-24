//! Gets a Samsung TV (VD) certificate without Tizen Studio.
//!
//! Samsung's sign-in hands its token only to http://localhost:4794/signin/callback, on the computer
//! whose browser signed in (it refuses any other redirect_uri). So a tiny helper script runs there:
//! it listens on that port, opens the sign-in, and turns Samsung's POST into a form that the browser
//! posts on to this server. The server has made the keys in the meantime, sends the certificate
//! requests to Samsung, stores the result like an uploaded .p12 and builds the frame app.
//!
//! The frame's DUID (part of the distributor certificate) comes from the frame itself over sdb, the
//! Tizen debug protocol (an adb dialect), once developer mode on the frame points at this server.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rsa::{pkcs1v15::SigningKey, pkcs8::EncodePrivateKey, pkcs8::EncodePublicKey, sha2::Sha512, signature::{SignatureEncoding, Signer as _}, PrivateKey};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::tizen::Signer;

pub const LOGIN_URL: &str = "https://account.samsung.com/mobile/account/check.do?serviceID=v285zxnl3h&actionID=StartOAuth2&accessToken=Y&redirect_uri=http://localhost:4794/signin/callback";
const API: &str = "https://svdca.samsungqbe.com/apis";
/// The CAs above the certificates Samsung issues (public, they are in every signed app).
const AUTHOR_CA: &[u8] = include_bytes!("samsung-ca/vd-author-ca.der");
const PARTNER_CA: &[u8] = include_bytes!("samsung-ca/vd-partner-ca.der");

// -- DER and certificate requests -------------------------------------------------------------

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    let n = content.len();
    if n < 0x80 {
        v.push(n as u8);
    } else {
        let b = n.to_be_bytes();
        let skip = b.iter().take_while(|x| **x == 0).count();
        v.push(0x80 | (b.len() - skip) as u8);
        v.extend_from_slice(&b[skip..]);
    }
    v.extend_from_slice(content);
    v
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    der(0x30, &parts.concat())
}

const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
const OID_EMAIL: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x01];
const OID_EXT_REQ: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x0E];
const OID_SAN: &[u8] = &[0x55, 0x1D, 0x11];
const OID_SHA512_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0D];

fn rdn(oid: &[u8], tag: u8, value: &str) -> Vec<u8> {
    der(0x31, &seq(&[der(0x06, oid), der(tag, value.as_bytes())]))
}

/// A PKCS#10 request (PEM), SHA512withRSA like Samsung's own tool. With `duids` it gets the
/// distributor subjectAltName: URN:tizen:packageid= and one URN:tizen:deviceid=… per frame.
pub fn csr(key: &PrivateKey, cn: &str, email: Option<&str>, duids: Option<&[String]>) -> Result<String> {
    let mut name = vec![rdn(OID_CN, 0x0C, cn)];
    if let Some(e) = email {
        name.push(rdn(OID_EMAIL, 0x16, e));
    }
    let spki = key.to_public_key().to_public_key_der().map_err(|e| anyhow!("{e}"))?.as_bytes().to_vec();
    let attrs = match duids {
        Some(ids) => {
            let mut names = vec![der(0x86, b"URN:tizen:packageid=")];
            names.extend(ids.iter().map(|d| der(0x86, format!("URN:tizen:deviceid={d}").as_bytes())));
            let ext = seq(&[der(0x06, OID_SAN), der(0x04, &seq(&names))]);
            der(0xA0, &seq(&[der(0x06, OID_EXT_REQ), der(0x31, &seq(&[ext]))]))
        }
        None => der(0xA0, &[]),
    };
    let info = seq(&[der(0x02, &[0]), seq(&name), spki, attrs]);
    let sig = SigningKey::<Sha512>::new(key.clone()).sign(&info).to_vec();
    let mut bits = vec![0u8];
    bits.extend(sig);
    let req = seq(&[info, seq(&[der(0x06, OID_SHA512_RSA), der(0x05, &[])]), der(0x03, &bits)]);
    Ok(pem("CERTIFICATE REQUEST", &req))
}

fn pem(label: &str, der: &[u8]) -> String {
    let b = B64.encode(der);
    let lines: Vec<&str> = b.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

/// Every certificate in a PEM text, as DER.
fn pem_certs(text: &str) -> Vec<Vec<u8>> {
    text.split("-----BEGIN CERTIFICATE-----")
        .skip(1)
        .filter_map(|p| p.split("-----END CERTIFICATE-----").next())
        .filter_map(|b| B64.decode(b.chars().filter(|c| !c.is_whitespace()).collect::<String>()).ok())
        .collect()
}

// -- Samsung's certificate service -------------------------------------------------------------

/// What Samsung's sign-in posts to the callback: a form field `code` holding JSON.
pub struct Login {
    pub token: String,
    pub user_id: String,
    pub email: String,
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Login {
    /// From the raw form body of Samsung's POST (as the helper passes it on).
    pub fn from_form(raw: &str) -> Result<Login> {
        let mut fields = std::collections::HashMap::new();
        for pair in raw.trim().split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            fields.insert(url_decode(k), url_decode(v));
        }
        let v: Value = match fields.get("code") {
            Some(c) => serde_json::from_str(c).context(tr!("Answer of the Samsung sign-in unreadable", "Antwort der Samsung-Anmeldung unlesbar"))?,
            None => serde_json::to_value(&fields)?,
        };
        let s = |k: &str| v.get(k).and_then(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string())));
        Ok(Login {
            token: s("access_token").ok_or_else(|| anyhow!(tr!("The Samsung sign-in delivered no token", "Die Samsung-Anmeldung hat kein Token geliefert")))?,
            user_id: s("userId").or_else(|| s("user_id")).ok_or_else(|| anyhow!(tr!("The Samsung sign-in delivered no user ID", "Die Samsung-Anmeldung hat keine Nutzer-ID geliefert")))?,
            email: s("inputEmailID").or_else(|| s("email")).unwrap_or_default(),
        })
    }
}

/// POST multipart/form-data the way Samsung's certificate extension does.
fn post_form(path: &str, fields: &[(&str, &str)], csr: (&str, &str)) -> Result<String> {
    let mut body = String::new();
    for (k, v) in fields {
        body += &format!("--*****\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n");
    }
    body += &format!("--*****\r\nContent-Disposition: form-data; name=\"csr\"; filename=\"{0}\"\r\n\r\n{1}\r\n--*****--\r\n", csr.0, csr.1);
    let agent: ureq::Agent = ureq::config::Config::builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = agent
        .post(&format!("{API}{path}"))
        .header("content-type", "multipart/form-data; boundary=\"*****\"")
        .send(body.as_bytes())?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    if status == 200 {
        return Ok(text);
    }
    let detail = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["error"]["description"].as_str().or(v["error"]["name"].as_str()).map(String::from))
        .unwrap_or_else(|| text.chars().take(200).collect());
    if status == 403 {
        bail!(tr!("Samsung is not taking further requests right now (403). Please try again in an hour. {detail}", "Samsung lässt gerade keine weiteren Anfragen zu (403). Bitte in einer Stunde nochmal. {detail}"));
    }
    if status == 401 {
        bail!(tr!("Samsung refuses the sign-in ({detail}). Does the Samsung account have an email address?", "Samsung lehnt die Anmeldung ab ({detail}). Hat das Samsung-Konto eine E-Mail-Adresse?"));
    }
    bail!(tr!("Samsung answers with {status}: {detail}", "Samsung antwortet mit {status}: {detail}"))
}

pub struct Keys {
    pub author: PrivateKey,
    pub distributor: PrivateKey,
}

pub fn new_keys() -> Result<Keys> {
    let mut rng = getrandom::SysRng;
    Ok(Keys { author: PrivateKey::new(&mut rng, 2048)?, distributor: PrivateKey::new(&mut rng, 2048)? })
}

fn signer(key: &PrivateKey, issued: &str, ca: &[u8]) -> Result<Signer> {
    let mut certs = pem_certs(issued);
    if certs.is_empty() {
        let start = issued.chars().take(200).collect::<String>();
        bail!(tr!("Samsung sent no certificate: {start}", "Samsung hat kein Zertifikat geschickt: {start}"));
    }
    if certs.len() == 1 {
        certs.push(ca.to_vec());
    }
    Signer::from_parts(key.to_pkcs8_der().map_err(|e| anyhow!("{e}"))?.as_bytes(), certs)
}

/// Asks Samsung for an author and a Partner distributor certificate for these frames.
pub fn request(login: &Login, keys: &Keys, duids: &[String]) -> Result<(Signer, Signer)> {
    let base = [("access_token", login.token.as_str()), ("user_id", login.user_id.as_str()), ("platform", "VD")];
    let author_csr = csr(&keys.author, "rahmen", None, None)?;
    let author = post_form("/v3/authors", &base, ("author.csr", &author_csr)).context(tr!("author certificate", "Autor-Zertifikat"))?;
    let email = if login.email.contains('@') { Some(login.email.as_str()) } else { None };
    let dist_csr = csr(&keys.distributor, "TizenSDK", email, Some(duids))?;
    let mut fields = base.to_vec();
    fields.extend([("privilege_level", "Partner"), ("developer_type", "Individual")]);
    // Samsung's tool asks for the device profile first; for TVs it is not needed, so failures are fine.
    if let Err(e) = post_form("/v1/distributors", &fields, ("distributor.csr", &dist_csr)) {
        tracing::info!("Samsung device profile: {e:#}");
    }
    let dist = post_form("/v3/distributors", &fields, ("distributor.csr", &dist_csr)).context(tr!("distributor certificate", "Verteiler-Zertifikat"))?;
    Ok((signer(&keys.author, &author, AUTHOR_CA)?, signer(&keys.distributor, &dist, PARTNER_CA)?))
}

// -- one pending sign-in ---------------------------------------------------------------------

pub struct Pending {
    pub code: String,
    pub duids: Vec<String>,
    pub origin: String,
    /// the web app's language when the sign-in started: the helper is fetched by curl, which has none
    pub lang: crate::i18n::Lang,
    pub until: Instant,
    pub keys: Arc<Mutex<Option<Result<Keys, String>>>>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);

/// Starts a sign-in: remembers the frames and makes the keys in the background (slow on a Pi).
pub fn start(duids: Vec<String>, origin: String) -> String {
    let code: String = (0..24).map(|_| format!("{:x}", rand::random::<u8>() & 15)).collect();
    let keys = Arc::new(Mutex::new(None));
    let k2 = keys.clone();
    std::thread::spawn(move || {
        let r = new_keys().map_err(|e| e.to_string());
        *k2.lock().unwrap() = Some(r);
    });
    *PENDING.lock().unwrap() = Some(Pending { code: code.clone(), duids, origin, lang: crate::i18n::lang(), until: Instant::now() + Duration::from_secs(30 * 60), keys });
    code
}

/// The pending sign-in with this code, if it is still valid.
pub fn origin_for(code: &str) -> Option<String> {
    let p = PENDING.lock().unwrap();
    p.as_ref().filter(|p| p.code == code && Instant::now() < p.until).map(|p| p.origin.clone())
}

/// The language of the pending sign-in with this code.
pub fn lang_for(code: &str) -> Option<crate::i18n::Lang> {
    let p = PENDING.lock().unwrap();
    p.as_ref().filter(|p| p.code == code).map(|p| p.lang)
}

/// Finishes the sign-in with Samsung's answer: returns both certificates.
pub fn finish(code: &str, raw: &str) -> Result<(Signer, Signer)> {
    let (duids, keys) = {
        let p = PENDING.lock().unwrap();
        let p = p.as_ref().filter(|p| p.code == code && Instant::now() < p.until).ok_or_else(|| anyhow!(tr!("This sign-in attempt has expired. Please start again in the web app.", "Dieser Anmeldeversuch ist abgelaufen. Bitte in der Web-App neu starten.")))?;
        (p.duids.clone(), p.keys.clone())
    };
    let login = Login::from_form(raw)?;
    let started = Instant::now();
    let keys = loop {
        if let Some(r) = keys.lock().unwrap().take() {
            break r.map_err(|e| anyhow!(tr!("Keys: {e}", "Schlüssel: {e}")))?;
        }
        if started.elapsed() > Duration::from_secs(120) {
            bail!(tr!("The keys did not get finished", "Die Schlüssel sind nicht fertig geworden"));
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let r = request(&login, &keys, &duids)?;
    *PENDING.lock().unwrap() = None;
    Ok(r)
}

// -- helper scripts ----------------------------------------------------------------------------

fn safe_origin(o: &str) -> Result<()> {
    let ok = (o.starts_with("http://") || o.starts_with("https://")) && o.chars().all(|c| c.is_ascii_alphanumeric() || ":/.-[]_".contains(c));
    if !ok {
        bail!(tr!("invalid address", "ungültige Adresse"));
    }
    Ok(())
}

fn form_html(origin: &str, code: &str) -> String {
    let wait = tr!("One moment, getting the certificate ...", "Einen Moment, das Zertifikat wird geholt ...");
    format!("<!doctype html><meta charset=utf-8><title>rahmen</title><p style=font-family:sans-serif>{wait}</p><form id=f method=post action=\"{origin}/frame-cert/samsung\"><input type=hidden name=c value=\"{code}\"><input type=hidden name=raw value=\"RAW\"></form><script>document.getElementById('f').submit()</script>")
}

/// For Windows (PowerShell 5.1): `irm …/frame-cert/helper.ps1?c=… | iex`.
pub fn helper_ps1(origin: &str, code: &str) -> Result<String> {
    safe_origin(origin)?;
    let html = form_html(origin, code).replace('\'', "''");
    // console texts: single-quoted PowerShell strings, so no apostrophes in them
    let busy = tr!("Port 4794 is in use. Is Tizen Studio still running? Please close it and try again.", "Port 4794 ist belegt. Läuft noch Tizen Studio? Bitte schließen und nochmal.");
    let opening = tr!("The browser now opens the Samsung sign-in ...", "Der Browser öffnet jetzt die Anmeldung bei Samsung ...");
    let done = tr!("Signed in. The server does the rest, see the browser. This window can be closed.", "Angemeldet. Den Rest macht der Server, schau in den Browser. Dieses Fenster kann zu.");
    let none = tr!("No sign-in arrived. Please start again in the web app.", "Keine Anmeldung angekommen. Bitte in der Web-App nochmal starten.");
    Ok(format!(
        r#"$ErrorActionPreference = 'Stop'
$login = '{LOGIN_URL}'
$html = '{html}'
$ls = @()
foreach ($a in @([System.Net.IPAddress]::Loopback, [System.Net.IPAddress]::IPv6Loopback)) {{
  try {{ $l = New-Object System.Net.Sockets.TcpListener $a, 4794; $l.Start(); $ls += $l }} catch {{ }}
}}
if ($ls.Count -eq 0) {{ Write-Host '{busy}'; return }}
Write-Host '{opening}'
Start-Process $login
$until = (Get-Date).AddMinutes(15)
$done = $false
while (-not $done -and (Get-Date) -lt $until) {{
  $c = $null
  foreach ($l in $ls) {{ if ($l.Pending()) {{ $c = $l.AcceptTcpClient(); break }} }}
  if ($c -eq $null) {{ Start-Sleep -Milliseconds 100; continue }}
  try {{
    $s = $c.GetStream(); $s.ReadTimeout = 15000
    $ms = New-Object System.IO.MemoryStream
    $b = New-Object byte[] 65536
    $text = ''; $i = -1; $len = 0
    while ($true) {{
      $n = $s.Read($b, 0, $b.Length); if ($n -le 0) {{ break }}
      $ms.Write($b, 0, $n)
      $text = [System.Text.Encoding]::UTF8.GetString($ms.ToArray())
      $i = $text.IndexOf("`r`n`r`n")
      if ($i -ge 0) {{
        if ($text.Substring(0, $i) -match '(?im)^content-length:\s*(\d+)') {{ $len = [int]$matches[1] }}
        if (($ms.Length - $i - 4) -ge $len) {{ break }}
      }}
    }}
    if ($i -ge 0 -and $text.StartsWith('POST /signin/callback')) {{
      $raw = $text.Substring($i + 4)
      $page = $html.Replace('RAW', [System.Net.WebUtility]::HtmlEncode($raw))
      $done = $true
    }} else {{ $page = '' }}
    $body = [System.Text.Encoding]::UTF8.GetBytes($page)
    $st = if ($done) {{ '200 OK' }} else {{ '404 Not Found' }}
    $head = [System.Text.Encoding]::ASCII.GetBytes("HTTP/1.1 $st`r`nContent-Type: text/html; charset=utf-8`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n")
    $s.Write($head, 0, $head.Length); $s.Write($body, 0, $body.Length); $s.Flush()
  }} catch {{ }} finally {{ $c.Close() }}
}}
foreach ($l in $ls) {{ $l.Stop() }}
if ($done) {{ Write-Host '{done}' }} else {{ Write-Host '{none}' }}
"#
    ))
}

/// For Windows: a .cmd to double-click. Windows 11 runs downloaded .ps1 files only when signed
/// (RemoteSigned), and Defender blocks "irm | iex" lines, so the .cmd starts PowerShell on its own
/// lower part. Execution policy does not apply to a script block.
pub fn helper_cmd(origin: &str, code: &str) -> Result<String> {
    let ps = helper_ps1(origin, code)?;
    let title = tr!("rahmen: Samsung sign-in", "rahmen: Anmeldung bei Samsung");
    let head = format!("@echo off\r\ntitle {title}\r\nset \"RAHMEN_CMD=%~f0\"\r\npowershell -NoProfile -Command \"$s = [IO.File]::ReadAllText($env:RAHMEN_CMD); & ([ScriptBlock]::Create($s.Substring($s.IndexOf('#' + 'PS'))))\"\r\necho.\r\npause\r\nexit /b\r\n#PS\r\n");
    Ok(format!("{head}{}", ps.replace("\r\n", "\n").replace('\n', "\r\n")))
}

/// For macOS and Linux (perl is there on both): `curl -fsS …/frame-cert/helper.pl?c=… | perl`.
pub fn helper_pl(origin: &str, code: &str) -> Result<String> {
    safe_origin(origin)?;
    let html = form_html(origin, code).replace('\\', "\\\\").replace('\'', "\\'");
    // console texts: in double-quoted Perl strings, ASCII only
    let busy = tr!("Port 4794 is in use. Is Tizen Studio still running? Please close it and try again.", "Port 4794 ist belegt. Laeuft noch Tizen Studio? Bitte schliessen und nochmal.");
    let opening = tr!("The browser now opens the Samsung sign-in ...", "Der Browser oeffnet jetzt die Anmeldung bei Samsung ...");
    let done = tr!("Signed in. The server does the rest, see the browser.", "Angemeldet. Den Rest macht der Server, schau in den Browser.");
    let none = tr!("No sign-in arrived. Please start again in the web app.", "Keine Anmeldung angekommen. Bitte in der Web-App nochmal starten.");
    Ok(format!(
        r#"use strict; use warnings; use IO::Socket::INET; use IO::Select;
my $login = '{LOGIN_URL}';
my $html = '{html}';
my @ls;
my $l4 = IO::Socket::INET->new(LocalAddr => '127.0.0.1', LocalPort => 4794, Listen => 5, ReuseAddr => 1);
push @ls, $l4 if $l4;
eval {{ require IO::Socket::IP; my $l6 = IO::Socket::IP->new(LocalHost => '::1', LocalPort => 4794, Listen => 5, ReuseAddr => 1); push @ls, $l6 if $l6; }};
die "{busy}\n" unless @ls;
my $sel = IO::Select->new(@ls);
print "{opening}\n";
system($^O eq 'darwin' ? 'open' : 'xdg-open', $login);
my $until = time + 900;
while (time < $until) {{
  my @r = $sel->can_read(1) or next;
  for my $l (@r) {{
    my $c = $l->accept or next;
    my ($data, $head, $len) = ('', undef, 0);
    while (1) {{
      my $n = sysread($c, my $buf, 65536); last unless $n; $data .= $buf;
      if (!defined $head && $data =~ /\r\n\r\n/) {{ ($head) = split /\r\n\r\n/, $data, 2; $len = $head =~ /content-length:\s*(\d+)/i ? $1 : 0; }}
      last if defined $head && length($data) - length($head) - 4 >= $len;
    }}
    if (defined $head && $head =~ m{{^POST /signin/callback}}) {{
      my $raw = substr($data, length($head) + 4);
      $raw =~ s/([&<>"'])/sprintf('&#%d;', ord $1)/ge;
      (my $page = $html) =~ s/RAW/$raw/;
      print $c "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: " . length($page) . "\r\nConnection: close\r\n\r\n$page";
      close $c;
      print "{done}\n";
      exit 0;
    }}
    print $c "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    close $c;
  }}
}}
print "{none}\n";
"#
    ))
}

// -- sdb: the frame's DUID ---------------------------------------------------------------------

const A_CNXN: u32 = 0x4e58_4e43;
const A_OPEN: u32 = 0x4e45_504f;
const A_OKAY: u32 = 0x5941_4b4f;
const A_CLSE: u32 = 0x4553_4c43;
const A_WRTE: u32 = 0x4554_5257;

fn sdb_send(s: &mut TcpStream, cmd: u32, a0: u32, a1: u32, data: &[u8]) -> Result<()> {
    let sum: u32 = data.iter().map(|b| *b as u32).sum();
    let mut m = Vec::with_capacity(24 + data.len());
    for v in [cmd, a0, a1, data.len() as u32, sum, cmd ^ 0xffff_ffff] {
        m.extend_from_slice(&v.to_le_bytes());
    }
    m.extend_from_slice(data);
    s.write_all(&m)?;
    Ok(())
}

fn sdb_recv(s: &mut TcpStream) -> Result<(u32, u32, u32, Vec<u8>)> {
    let mut h = [0u8; 24];
    s.read_exact(&mut h)?;
    let w = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
    let len = w(12) as usize;
    if len > 1 << 20 {
        bail!(tr!("sdb: unexpected answer", "sdb: unerwartete Antwort"));
    }
    let mut d = vec![0u8; len];
    s.read_exact(&mut d)?;
    Ok((w(0), w(4), w(8), d))
}

/// Runs a shell command on a Tizen device over sdb (port 26101) and returns its output.
pub fn sdb_shell(ip: IpAddr, command: &str) -> Result<String> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::new(ip, 26101), Duration::from_secs(2))?;
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    sdb_send(&mut s, A_CNXN, 0x0200_0000, 256 * 1024, b"host::\0")?;
    loop {
        let (cmd, _, _, d) = sdb_recv(&mut s)?;
        if cmd == A_CNXN {
            tracing::info!("sdb {ip}: {}", String::from_utf8_lossy(&d).trim_end_matches('\0'));
            break;
        }
    }
    sdb_send(&mut s, A_OPEN, 1, 0, format!("shell:{command}\0").as_bytes())?;
    let mut out = Vec::new();
    loop {
        let (cmd, a0, _, d) = match sdb_recv(&mut s) {
            Ok(m) => m,
            Err(_) if !out.is_empty() => break,
            Err(e) => return Err(e),
        };
        match cmd {
            A_WRTE => {
                out.extend_from_slice(&d);
                sdb_send(&mut s, A_OKAY, 1, a0, &[])?;
            }
            A_CLSE => break,
            _ => {}
        }
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// The DUID of the frame at this address, if developer mode lets us in.
pub fn duid_at(ip: IpAddr) -> Result<String> {
    let out = sdb_shell(ip, "0 getduid")?;
    let d: String = out.trim().chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if d.len() < 8 {
        let got = out.trim();
        bail!(tr!("The frame delivered no device ID ({got})", "Der Rahmen hat keine Geräte-ID geliefert ({got})"));
    }
    Ok(d)
}

/// Looks for a device with sdb open: first at the given addresses, then in our /24.
pub fn find_duid(known: &[IpAddr], own: Option<IpAddr>) -> Result<(IpAddr, String)> {
    let mut last = None;
    for ip in known {
        match duid_at(*ip) {
            Ok(d) => return Ok((*ip, d)),
            Err(e) => last = Some(e),
        }
    }
    if let Some(IpAddr::V4(me)) = own {
        let o = me.octets();
        let open: Arc<Mutex<Vec<IpAddr>>> = Arc::default();
        let threads: Vec<_> = (1..255u8)
            .filter(|i| *i != o[3])
            .map(|i| {
                let ip = IpAddr::from([o[0], o[1], o[2], i]);
                let open = open.clone();
                std::thread::spawn(move || {
                    if TcpStream::connect_timeout(&SocketAddr::new(ip, 26101), Duration::from_millis(600)).is_ok() {
                        open.lock().unwrap().push(ip);
                    }
                })
            })
            .collect();
        for t in threads {
            let _ = t.join();
        }
        for ip in open.lock().unwrap().iter().filter(|ip| !known.contains(ip)) {
            match duid_at(*ip) {
                Ok(d) => return Ok((*ip, d)),
                Err(e) => last = Some(e),
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow!(tr!("No frame in developer mode found", "Kein Rahmen im Entwicklermodus gefunden"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_from_samsung_form() {
        let json = r#"{"access_token":"abc123","userId":"u42","inputEmailID":"a@b.de","access_token_expires_in":"3600"}"#;
        let enc: String = json.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let l = Login::from_form(&format!("code={enc}&state=")).unwrap();
        assert_eq!((l.token.as_str(), l.user_id.as_str(), l.email.as_str()), ("abc123", "u42", "a@b.de"));
        assert!(Login::from_form("code=%7B%7D").is_err());
    }

    #[test]
    fn helpers_embed_origin_and_code() {
        let ps = helper_ps1("http://192.0.2.5:8765", "c0de").unwrap();
        assert!(ps.contains("action=\"http://192.0.2.5:8765/frame-cert/samsung\"") && ps.contains("value=\"c0de\""));
        assert!(helper_pl("http://x'; rm -rf /", "c").is_err());
        assert!(helper_pl("http://raspberrypi:8765", "c").unwrap().contains("4794"));
    }

    #[tokio::test]
    async fn helpers_speak_the_browsers_language() {
        use crate::i18n::{scope, Lang};
        let o = "http://192.0.2.5:8765";
        let en = scope(Lang::En, async { helper_cmd(o, "c").unwrap() }).await;
        assert!(en.contains("Port 4794 is in use") && en.contains("title rahmen: Samsung sign-in\r\n"));
        assert!(en.contains("\r\n#PS\r\n") && !en.replace("\r\n", "").contains('\n'));
        let de = scope(Lang::De, async { helper_ps1(o, "c").unwrap() }).await;
        assert!(de.contains("Läuft noch Tizen Studio?") && de.contains("das Zertifikat wird geholt"));
        let pl = scope(Lang::De, async { helper_pl(o, "c").unwrap() }).await;
        assert!(pl.contains("Laeuft noch Tizen Studio?") && pl.is_ascii());
        let pl = scope(Lang::En, async { helper_pl(o, "c").unwrap() }).await;
        assert!(pl.contains("No sign-in arrived") && pl.is_ascii());
    }

    /// A request is signed SHA512withRSA by its own key, over exactly its info part.
    #[test]
    fn csr_is_signed_by_its_key() {
        use rsa::pkcs8::DecodePrivateKey;
        use rsa::signature::Verifier;
        // one DER element: tag, the whole element, and what follows it
        fn el(b: &[u8]) -> (u8, &[u8], &[u8]) {
            let (len, head) = match b[1] {
                n if n < 0x80 => (n as usize, 2),
                n => {
                    let k = (n & 0x7f) as usize;
                    (b[2..2 + k].iter().fold(0usize, |a, x| a << 8 | *x as usize), 2 + k)
                }
            };
            (b[0], &b[..head + len], &b[head + len..])
        }
        fn inner(e: &[u8]) -> &[u8] {
            let (_, whole, _) = el(e);
            let head = if whole[1] < 0x80 { 2 } else { 2 + (whole[1] & 0x7f) as usize };
            &whole[head..]
        }
        let der = B64.decode(include_str!("testdata/package-test.key.b64").trim()).unwrap();
        let key = PrivateKey::from_pkcs8_der(&der).unwrap();
        let pem = csr(&key, "TizenSDK", Some("a@b.de"), Some(&["ABCDEF12345".into()])).unwrap();
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let req = B64.decode(body).unwrap();
        let (tag, _, _) = el(&req);
        assert_eq!(tag, 0x30);
        let (_, info, rest) = el(inner(&req));
        let (_, _, rest) = el(rest); // the algorithm
        let (tag, bits, _) = el(rest);
        assert_eq!(tag, 0x03);
        let sig = &inner(bits)[1..]; // no unused bits
        let s = rsa::pkcs1v15::Signature::try_from(sig).unwrap();
        let vk = rsa::pkcs1v15::VerifyingKey::<Sha512>::new(key.to_public_key());
        assert!(vk.verify(info, &s).is_ok());
        let mut other = info.to_vec();
        *other.last_mut().unwrap() ^= 1;
        assert!(vk.verify(&other, &s).is_err());
    }

    /// Writes test CSRs to the temp folder, to check with `openssl req -verify -text -in …`:
    /// cargo test --release write_csr -- --ignored --nocapture
    #[test]
    #[ignore]
    fn write_csr() {
        let k = new_keys().unwrap();
        let dir = std::env::temp_dir();
        std::fs::write(dir.join("rahmen-author.csr"), csr(&k.author, "rahmen", None, None).unwrap()).unwrap();
        std::fs::write(dir.join("rahmen-distributor.csr"), csr(&k.distributor, "TizenSDK", Some("a@b.de"), Some(&["ABCDEF12345".into()])).unwrap()).unwrap();
        println!("{}", dir.display());
    }

    /// Asks a real frame for its DUID: RAHMEN_TEST_SDB=192.168.x.y cargo test --release sdb_duid -- --ignored --nocapture
    #[test]
    #[ignore]
    fn sdb_duid() {
        let ip: IpAddr = std::env::var("RAHMEN_TEST_SDB").unwrap().parse().unwrap();
        println!("DUID: {}", duid_at(ip).unwrap());
    }
}
