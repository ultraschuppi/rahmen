//! Builds the frame app package (.wgt) on the server and signs it with the user's Samsung
//! certificate, so nobody needs Tizen Studio to put the app on the frame.
//!
//! The app itself (frame-app/, from tesserae.em32dx) is compiled into this binary. The server writes
//! its own address into config.json, numbers the build, and signs it the way Tizen Studio does
//! (W3C "XML Digital Signatures for Widgets"): author-signature.xml over every file, then
//! signature1.xml (distributor) over every file and the author signature. RSA-SHA512, exclusive
//! C14N for SignedInfo, C14N 1.1 for the signature properties. Since we write the XML ourselves it
//! is already canonical, so canonicalisation only adds the inherited namespace.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rsa::{
    pkcs1::EncodeRsaPublicKey,
    pkcs1v15::SigningKey,
    pkcs8::DecodePrivateKey,
    signature::{SignatureEncoding, Signer as _},
    RsaPrivateKey,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use std::io::Write;

use crate::db::Db;
use crate::library::Paths;

const DSIG: &str = "http://www.w3.org/2000/09/xmldsig#";
const KV_SIGNING: &str = "tizen.signing";
const KV_BUILD: &str = "tizen.build";
const KV_INPUTS: &str = "tizen.inputs";
pub const PACKAGE_ID: &str = "TessEM32dx";

/// The frame app as shipped with this server. config.json is written per build.
const APP_FILES: &[(&str, &[u8])] = &[
    ("config.xml", include_bytes!("../frame-app/config.xml")),
    ("css/app.css", include_bytes!("../frame-app/css/app.css")),
    ("icon.png", include_bytes!("../frame-app/icon.png")),
    ("index.html", include_bytes!("../frame-app/index.html")),
    ("js/cycle.js", include_bytes!("../frame-app/js/cycle.js")),
    ("js/main.js", include_bytes!("../frame-app/js/main.js")),
    ("js/platform/sim.js", include_bytes!("../frame-app/js/platform/sim.js")),
    ("js/platform/tizen.js", include_bytes!("../frame-app/js/platform/tizen.js")),
    ("js/store.js", include_bytes!("../frame-app/js/store.js")),
    ("js/tesserae-client.js", include_bytes!("../frame-app/js/tesserae-client.js")),
    ("js/ui.js", include_bytes!("../frame-app/js/ui.js")),
];

// -- certificates ------------------------------------------------------------------------------

/// A private key with its certificate chain (leaf first, DER).
#[derive(Clone, Serialize, Deserialize)]
pub struct Signer {
    /// PKCS#8 DER, base64
    key: String,
    /// DER, base64, leaf first
    certs: Vec<String>,
}

impl Signer {
    fn rsa(&self) -> Result<RsaPrivateKey> {
        RsaPrivateKey::from_pkcs8_der(&B64.decode(&self.key)?).map_err(|e| anyhow!(tr!("Key unreadable: {e}", "Schlüssel unlesbar: {e}")))
    }
    fn certs_der(&self) -> Vec<Vec<u8>> {
        self.certs.iter().filter_map(|c| B64.decode(c).ok()).collect()
    }
    fn leaf(&self) -> Vec<u8> {
        self.certs_der().into_iter().next().unwrap_or_default()
    }

    /// From a PKCS#8 key and its chain (leaf first, DER).
    pub fn from_parts(key_pkcs8: &[u8], certs: Vec<Vec<u8>>) -> Result<Signer> {
        let key = RsaPrivateKey::from_pkcs8_der(key_pkcs8).map_err(|e| anyhow!(tr!("Key unreadable: {e}", "Schlüssel unlesbar: {e}")))?;
        let pubkey = key.to_public_key().to_pkcs1_der().map_err(|e| anyhow!("{e}"))?;
        if !certs.first().is_some_and(|c| contains(c, pubkey.as_bytes())) {
            bail!(tr!("The certificate does not match the key", "Das Zertifikat passt nicht zum Schlüssel"));
        }
        Ok(Signer { key: B64.encode(key_pkcs8), certs: certs.iter().map(|c| B64.encode(c)).collect() })
    }

    /// Reads a .p12 from Tizen Studio's certificate manager (legacy PKCS#12 or PBES2/AES).
    pub fn from_p12(der: &[u8], password: &str) -> Result<Signer> {
        let (keys, certs) = p12_contents(der, password)?;
        let key_der = keys.into_iter().next().ok_or_else(|| anyhow!(tr!("No key in the file", "Kein Schlüssel in der Datei")))?;
        let key = RsaPrivateKey::from_pkcs8_der(&key_der).map_err(|_| anyhow!(tr!("The key is not an RSA key", "Der Schlüssel ist kein RSA-Schlüssel")))?;
        let pubkey = key.to_public_key().to_pkcs1_der().map_err(|e| anyhow!("{e}"))?;
        let (leaf, rest): (Vec<_>, Vec<_>) = certs.into_iter().partition(|c| contains(c, pubkey.as_bytes()));
        let leaf = leaf.into_iter().next().ok_or_else(|| anyhow!(tr!("No certificate for the key in the file", "Kein Zertifikat zum Schlüssel in der Datei")))?;
        let mut all = vec![leaf];
        all.extend(rest);
        Ok(Signer { key: B64.encode(&key_der), certs: all.iter().map(|c| B64.encode(c)).collect() })
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

/// One DER element: (tag, content, whole element, rest).
fn tlv(b: &[u8]) -> Option<(u8, &[u8], &[u8], &[u8])> {
    let tag = *b.first()?;
    let l0 = *b.get(1)? as usize;
    let (len, hdr) = if l0 < 0x80 {
        (l0, 2)
    } else {
        let n = l0 & 0x7f;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for i in 0..n {
            len = len << 8 | *b.get(2 + i)? as usize;
        }
        (len, 2 + n)
    };
    let end = hdr.checked_add(len)?;
    if end > b.len() {
        return None;
    }
    Some((tag, &b[hdr..end], &b[..end], &b[end..]))
}

/// The elements of a SEQUENCE/SET content.
fn items(mut b: &[u8]) -> Vec<(u8, &[u8], &[u8])> {
    let mut v = Vec::new();
    while let Some((t, c, all, rest)) = tlv(b) {
        v.push((t, c, all));
        b = rest;
    }
    v
}

/// The TBSCertificate fields after the optional version: serial, alg, issuer, validity, subject, spki, …
fn tbs_fields(cert: &[u8]) -> Option<Vec<(u8, &[u8], &[u8])>> {
    let (_, c, _, _) = tlv(cert)?;
    let (_, tbs, _, _) = tlv(c)?;
    let mut f = items(tbs);
    if f.first()?.0 == 0xA0 {
        f.remove(0);
    }
    Some(f)
}

/// notAfter as YYYY-MM-DD.
fn not_after(cert: &[u8]) -> Option<String> {
    let f = tbs_fields(cert)?;
    let v = items(f.get(3)?.1);
    let (tag, t, _) = v.get(1)?;
    let s = std::str::from_utf8(t).ok()?;
    let full = if *tag == 0x17 { format!("{}{}", if s[..2].parse::<u32>().ok()? < 50 { "20" } else { "19" }, s) } else { s.to_string() };
    Some(format!("{}-{}-{}", &full[0..4], &full[4..6], &full[6..8]))
}

/// The common name of the subject or issuer.
fn cn(name: &[u8]) -> Option<String> {
    for (_, rdn, _) in items(name) {
        for (_, atv, _) in items(rdn) {
            let a = items(atv);
            if a.len() == 2 && a[0].1 == [0x55, 0x04, 0x03] {
                return Some(String::from_utf8_lossy(a[1].1).into_owned());
            }
        }
    }
    None
}

/// Device ids (DUIDs) in a distributor certificate's subjectAltName (URN:tizen:deviceid=…).
fn duids(cert: &[u8]) -> Vec<String> {
    let pat = b"URN:tizen:deviceid=";
    let mut out = Vec::new();
    let mut i = 0;
    while i + pat.len() <= cert.len() {
        if &cert[i..i + pat.len()] == pat {
            // a GeneralName URI: tag 0x86, one length byte, then the text
            let start = i + pat.len();
            let len = if i >= 2 && cert[i - 2] == 0x86 { cert[i - 1] as usize } else { 0 };
            let end = if len > pat.len() { (i + len).min(cert.len()) } else { cert[start..].iter().position(|c| !c.is_ascii_alphanumeric()).map_or(cert.len(), |p| start + p) };
            if end > start {
                out.push(String::from_utf8_lossy(&cert[start..end]).into_owned());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn cert_info(s: &Signer) -> Value {
    let leaf = s.leaf();
    let f = tbs_fields(&leaf).unwrap_or_default();
    let issuer = f.get(2).and_then(|x| cn(x.1)).unwrap_or_default();
    json!({
        "subject": f.get(4).and_then(|x| cn(x.1)),
        "issuer": issuer,
        "not_after": not_after(&leaf),
        "duids": duids(&leaf),
        "partner": issuer.contains("Partner") || issuer.contains("Platform"),
        "samsung": issuer.contains("VD ") || issuer.contains("Samsung"),
    })
}

// -- PKCS#12 -----------------------------------------------------------------------------------

const OID_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01];
const OID_ENC_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x06];
const OID_KEY_BAG: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x0C, 0x0A, 0x01, 0x01];
const OID_SHROUDED_KEY_BAG: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x0C, 0x0A, 0x01, 0x02];
const OID_CERT_BAG: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x0C, 0x0A, 0x01, 0x03];

/// Private keys (PKCS#8 DER) and X.509 certificates (DER) in a .p12.
fn p12_contents(der: &[u8], password: &str) -> Result<(Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    // The p12 crate covers the classic algorithms (3DES/RC2 with SHA-1), which Tizen Studio uses.
    if let Ok(pfx) = p12::PFX::parse(der) {
        if let (Ok(keys), Ok(certs)) = (pfx.key_bags(password), pfx.cert_x509_bags(password)) {
            if !keys.is_empty() {
                return Ok((keys, certs));
            }
        }
    }
    // Newer files (OpenSSL 3, Java 17+) use PBES2 with AES.
    pbes2_contents(der, password)
}

fn pbes2_contents(der: &[u8], password: &str) -> Result<(Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    let bad = || anyhow!(tr!("The file is not a .p12 certificate", "Die Datei ist kein .p12-Zertifikat"));
    let (_, pfx, _, _) = tlv(der).ok_or_else(bad)?;
    let f = items(pfx);
    let auth = items(f.get(1).ok_or_else(bad)?.1); // ContentInfo
    if auth.first().map(|x| x.1) != Some(OID_DATA) {
        bail!(bad());
    }
    let (_, octets, _, _) = tlv(auth.get(1).ok_or_else(bad)?.1).ok_or_else(bad)?;
    let (_, safe, _, _) = tlv(octets).ok_or_else(bad)?;
    let (mut keys, mut certs) = (Vec::new(), Vec::new());
    let mut wrong_pw = false;
    for (_, ci, _) in items(safe) {
        let ci = items(ci);
        let Some((oid, content)) = ci.first().map(|x| x.1).zip(ci.get(1).map(|x| x.1)) else { continue };
        let contents: Vec<u8> = if oid == OID_DATA {
            tlv(content).map(|x| x.1.to_vec()).unwrap_or_default()
        } else if oid == OID_ENC_DATA {
            // [0] { EncryptedData { version, EncryptedContentInfo { type, alg, [0] ciphertext } } }
            let Some((_, ed, _, _)) = tlv(content) else { continue };
            let ed = items(ed);
            let Some(eci) = ed.get(1) else { continue };
            let eci = items(eci.1);
            let (Some(alg), Some(ct)) = (eci.get(1), eci.get(2)) else { continue };
            let scheme = <pkcs5::EncryptionScheme as pkcs8::der::Decode>::from_der(alg.2).map_err(|_| anyhow!(tr!("Unknown encryption in the .p12 file", "Unbekannte Verschlüsselung in der .p12-Datei")))?;
            match scheme.decrypt(password, ct.1) {
                Ok(p) => p,
                Err(_) => {
                    wrong_pw = true;
                    continue;
                }
            }
        } else {
            continue;
        };
        let Some((_, bags, _, _)) = tlv(&contents) else { continue };
        for (_, bag, _) in items(bags) {
            let b = items(bag);
            let (Some(id), Some(val)) = (b.first(), b.get(1)) else { continue };
            let Some((_, v, _, _)) = tlv(val.1) else { continue };
            let whole = tlv(val.1).map(|x| x.2).unwrap_or_default();
            let _ = v;
            if id.1 == OID_KEY_BAG {
                keys.push(whole.to_vec());
            } else if id.1 == OID_SHROUDED_KEY_BAG {
                let epki = pkcs8::EncryptedPrivateKeyInfo::try_from(whole).map_err(|_| bad())?;
                match epki.decrypt(password) {
                    Ok(doc) => keys.push(doc.as_bytes().to_vec()),
                    Err(_) => wrong_pw = true,
                }
            } else if id.1 == OID_CERT_BAG {
                // CertBag { certId, [0] { OCTET STRING cert } }
                let cb = items(v);
                if let Some(c) = cb.get(1).and_then(|x| tlv(x.1)) {
                    certs.push(c.1.to_vec());
                }
            }
        }
    }
    if keys.is_empty() {
        bail!(if wrong_pw {
            tr!("The password does not fit the certificate file", "Das Passwort passt nicht zur Zertifikatsdatei")
        } else {
            tr!("No key in the file (wrong password?)", "Kein Schlüssel in der Datei (Passwort falsch?)")
        });
    }
    Ok((keys, certs))
}

// -- signing -----------------------------------------------------------------------------------

fn b64wrap(b: &[u8]) -> String {
    let s = B64.encode(b);
    s.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join("\n")
}

/// Tizen percent-encodes the whole path, slashes included.
fn uri(path: &str) -> String {
    path.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// SignedInfo (as written) and the properties object of one signature.
fn signed_info(id: &str, role: &str, files: &[(String, Vec<u8>)]) -> (String, String) {
    let object = format!(
        r##"<Object Id="prop"><SignatureProperties xmlns:dsp="http://www.w3.org/2009/xmldsig-properties"><SignatureProperty Id="profile" Target="#{id}"><dsp:Profile URI="http://www.w3.org/ns/widgets-digsig#profile"></dsp:Profile></SignatureProperty><SignatureProperty Id="role" Target="#{id}"><dsp:Role URI="http://www.w3.org/ns/widgets-digsig#role-{role}"></dsp:Role></SignatureProperty><SignatureProperty Id="identifier" Target="#{id}"><dsp:Identifier></dsp:Identifier></SignatureProperty></SignatureProperties></Object>"##
    );
    let digest = r#"<DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha512"></DigestMethod>"#;
    let mut si = String::from("<SignedInfo>\n<CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"></CanonicalizationMethod>\n<SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#rsa-sha512\"></SignatureMethod>\n");
    for (p, data) in files {
        si += &format!("<Reference URI=\"{}\">\n{digest}\n<DigestValue>{}</DigestValue>\n</Reference>\n", uri(p), b64wrap(&Sha512::digest(data)));
    }
    let prop = object.replacen("<Object Id=\"prop\">", &format!("<Object xmlns=\"{DSIG}\" Id=\"prop\">"), 1);
    si += &format!(
        "<Reference URI=\"#prop\">\n<Transforms>\n<Transform Algorithm=\"http://www.w3.org/2006/12/xml-c14n11\"></Transform>\n</Transforms>\n{digest}\n<DigestValue>{}</DigestValue>\n</Reference>\n</SignedInfo>",
        b64wrap(&Sha512::digest(prop.as_bytes()))
    );
    (si, object)
}

/// What the signature value is computed over (exclusive C14N of SignedInfo).
fn canonical(si: &str) -> String {
    si.replacen("<SignedInfo>", &format!("<SignedInfo xmlns=\"{DSIG}\">"), 1)
}

fn assemble(id: &str, si: &str, sig: &[u8], certs: &[Vec<u8>], object: &str) -> String {
    let certs: String = certs.iter().map(|c| format!("<X509Certificate>\n{}\n</X509Certificate>\n", b64wrap(c))).collect();
    format!("<Signature xmlns=\"{DSIG}\" Id=\"{id}\">\n{si}\n<SignatureValue>\n{}\n</SignatureValue>\n<KeyInfo>\n<X509Data>\n{certs}</X509Data>\n</KeyInfo>\n{object}\n</Signature>", b64wrap(sig))
}

fn signature(id: &str, role: &str, files: &[(String, Vec<u8>)], s: &Signer) -> Result<String> {
    let (si, object) = signed_info(id, role, files);
    let sig = SigningKey::<Sha512>::new(s.rsa()?).sign(canonical(&si).as_bytes()).to_vec();
    Ok(assemble(id, &si, &sig, &s.certs_der(), &object))
}

/// A signed .wgt (zip) of the given files.
pub fn package(files: &[(String, Vec<u8>)], author: &Signer, distributor: &Signer) -> Result<Vec<u8>> {
    let mut files = files.to_vec();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let author_xml = signature("AuthorSignature", "author", &files, author)?;
    let mut dist_files = vec![("author-signature.xml".to_string(), author_xml.clone().into_bytes())];
    dist_files.extend(files.iter().cloned());
    let dist_xml = signature("DistributorSignature", "distributor", &dist_files, distributor)?;
    let mut all = dist_files;
    all.push(("signature1.xml".to_string(), dist_xml.into_bytes()));
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    // Made on Unix whatever the host (zip 9 says DOS on Windows), as zip 2 wrote it.
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).system(zip::System::Unix);
    for (name, data) in &all {
        zip.start_file(name.as_str(), opt)?;
        zip.write_all(data)?;
    }
    Ok(zip.finish()?.into_inner())
}

// -- the app ---------------------------------------------------------------------------------

fn base_version() -> (u32, u32, u32) {
    let xml = String::from_utf8_lossy(APP_FILES[0].1);
    let v = xml.split("<widget").nth(1).and_then(|w| w.split("version=\"").nth(1)).and_then(|v| v.split('"').next()).unwrap_or("0.1.0");
    let n: Vec<u32> = v.split('.').filter_map(|x| x.parse().ok()).collect();
    (n.first().copied().unwrap_or(0), n.get(1).copied().unwrap_or(1), n.get(2).copied().unwrap_or(0))
}

fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let n: Vec<u32> = v.split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    Some((*n.first()?, n.get(1).copied().unwrap_or(0), n.get(2).copied().unwrap_or(0)))
}

/// The app's version: the server's (0.4.1), unless the last build or the package there is not
/// below it; then one above, since the frame only installs a higher version.
fn next_version(last: Option<&str>, installed: Option<&str>) -> String {
    let server = parse_version(env!("CARGO_PKG_VERSION")).unwrap_or((0, 1, 0));
    let (maj, min, _) = base_version();
    // builds before 0.4.2 stored only the patch of 0.1.x
    let last = last.and_then(|l| if l.contains('.') { parse_version(l) } else { l.parse().ok().map(|p| (maj, min, p)) });
    let bump = |v: (u32, u32, u32)| (v.0, v.1, v.2 + 1);
    let v = [Some(server), last.map(bump), installed.and_then(parse_version).map(bump)].into_iter().flatten().max().unwrap_or(server);
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// The app's files for one build: our address in config.json, the build's version in config.xml.
pub fn app_files(server_url: &str, version: &str) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = APP_FILES
        .iter()
        .map(|(n, d)| {
            let mut d = d.to_vec();
            if *n == "config.xml" {
                let xml = String::from_utf8_lossy(&d).into_owned();
                if let Some(w) = xml.find("<widget") {
                    if let Some(off) = xml[w..].find("version=\"") {
                        let s = w + off + 9;
                        if let Some(e) = xml[s..].find('"') {
                            d = format!("{}{}{}", &xml[..s], version, &xml[s + e..]).into_bytes();
                        }
                    }
                }
            }
            (n.to_string(), d)
        })
        .collect();
    let cfg = json!({ "fwVersion": version, "serverUrl": server_url, "installUrl": format!("{server_url}/install") });
    v.push(("config.json".into(), cfg.to_string().into_bytes()));
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[derive(Serialize, Deserialize)]
struct Stored {
    author: Signer,
    distributor: Signer,
}

fn stored(db: &Db) -> Option<Stored> {
    serde_json::from_str(&db.get_kv(KV_SIGNING)?).ok()
}

/// Checks and saves the user's certificates, then builds the app.
pub fn set_certificates(db: &Db, paths: &Paths, server_url: Option<&str>, author: Signer, distributor: Signer) -> Result<Value> {
    let ai = cert_info(&author);
    let di = cert_info(&distributor);
    if di["duids"].as_array().is_none_or(|a| a.is_empty()) {
        bail!(tr!(
            "The distributor certificate (distributor.p12) holds no device ID. Is it perhaps the author certificate?",
            "Das Verteiler-Zertifikat (distributor.p12) enthält keine Geräte-ID. Ist es vielleicht das Autor-Zertifikat?"
        ));
    }
    // a test signature, so a broken key fails here and not on the frame
    signature("AuthorSignature", "author", &[("x".into(), b"x".to_vec())], &author)?;
    signature("DistributorSignature", "distributor", &[("x".into(), b"x".to_vec())], &distributor)?;
    db.set_kv(KV_SIGNING, &serde_json::to_string(&Stored { author, distributor })?)?;
    db.set_kv(KV_INPUTS, "")?;
    let (who, until) = (ai["subject"].as_str().unwrap_or("?"), di["not_after"].as_str().unwrap_or("?"));
    db.event("info", &trh!("Samsung certificate saved ({who}, valid until {until})", "Samsung-Zertifikat gespeichert ({who}, gültig bis {until})"), None);
    ensure_package(db, paths, server_url)?;
    Ok(status(db, paths, server_url))
}

pub fn clear_certificates(db: &Db) -> Result<()> {
    db.set_kv(KV_SIGNING, "")?;
    db.set_kv(KV_INPUTS, "")?;
    db.event("info", &trh!("Samsung certificate deleted", "Samsung-Zertifikat gelöscht"), None);
    Ok(())
}

/// Builds and signs a new package when there is a certificate and the app or our address changed.
/// Returns the new version, if it built one.
pub fn ensure_package(db: &Db, paths: &Paths, server_url: Option<&str>) -> Result<Option<String>> {
    let Some(s) = stored(db) else { return Ok(None) };
    let url = server_url.context(tr!("The server's own network address is not known", "Die eigene Adresse im Netz ist nicht bekannt"))?;
    let mut h = Sha256::new();
    h.update(url.as_bytes());
    // a new server version builds a new app, numbered like the server
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    for (n, d) in APP_FILES {
        h.update(n.as_bytes());
        h.update(d);
    }
    let inputs = format!("{:x}", h.finalize());
    let present = crate::library::package(paths).is_some_and(|p| p.package_id == PACKAGE_ID);
    if present && db.get_kv(KV_INPUTS).as_deref() == Some(inputs.as_str()) {
        return Ok(None);
    }
    let version = next_version(db.get_kv(KV_BUILD).as_deref(), crate::library::package(paths).map(|p| p.version).as_deref());
    let wgt = package(&app_files(url, &version), &s.author, &s.distributor)?;
    std::fs::create_dir_all(&paths.install)?;
    let tmp = paths.install.join("build.part");
    std::fs::write(&tmp, &wgt)?;
    for e in std::fs::read_dir(&paths.install)?.flatten() {
        if e.path().extension().is_some_and(|x| x == "wgt") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    std::fs::rename(&tmp, paths.install.join(format!("{PACKAGE_ID}.wgt")))?;
    db.set_kv(KV_BUILD, &version)?;
    db.set_kv(KV_INPUTS, &inputs)?;
    db.event("info", &trh!("Frame app {version} built and signed (server {url})", "Rahmen-App {version} gebaut und signiert (Server {url})"), None);
    Ok(Some(version))
}

/// What the web app shows on the frame app page.
pub fn status(db: &Db, paths: &Paths, server_url: Option<&str>) -> Value {
    let s = stored(db);
    let pkg = crate::library::package(paths);
    let (a, b, c) = base_version();
    let app_version = format!("{a}.{b}.{c}");
    json!({
        "certificate": s.as_ref().map(|s| json!({ "author": cert_info(&s.author), "distributor": cert_info(&s.distributor) })),
        "package": pkg.map(|p| json!({"version": p.version, "package_id": p.package_id})),
        "server_url": server_url,
        "app_version": app_version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs8::EncodePrivateKey;

    fn fake_signer() -> Signer {
        let key = RsaPrivateKey::new(&mut rand08(), 2048).unwrap();
        let pk = key.to_public_key().to_pkcs1_der().unwrap();
        let mut cert = b"fake-cert:".to_vec();
        cert.extend_from_slice(pk.as_bytes());
        cert.extend_from_slice(&[0x86, 29]);
        cert.extend_from_slice(b"URN:tizen:deviceid=ABCDEF1234");
        cert.push(0x30);
        Signer { key: B64.encode(key.to_pkcs8_der().unwrap().as_bytes()), certs: vec![B64.encode(&cert)] }
    }

    fn rand08() -> argon2::password_hash::rand_core::OsRng {
        argon2::password_hash::rand_core::OsRng
    }

    #[test]
    fn app_version_follows_server() {
        let s = env!("CARGO_PKG_VERSION");
        assert_eq!(next_version(Some("9"), Some("0.1.9")), s);
        assert_eq!(next_version(None, None), s);
        let (a, b, c) = parse_version(s).unwrap();
        assert_eq!(next_version(Some(s), Some(s)), format!("{a}.{b}.{}", c + 1));
        assert_eq!(next_version(Some("200.0.0"), None), "200.0.1");
    }

    #[test]
    fn uri_encodes_slashes() {
        assert_eq!(uri("js/platform/tizen.js"), "js%2Fplatform%2Ftizen.js");
        assert_eq!(uri("a b.js"), "a%20b.js");
    }

    #[test]
    fn builds_signed_package() {
        let s = fake_signer();
        assert_eq!(duids(&s.leaf()), vec!["ABCDEF1234"]);
        let files = app_files("http://10.0.0.2:8765", "0.1.42");
        let cfg = String::from_utf8(files.iter().find(|f| f.0 == "config.json").unwrap().1.clone()).unwrap();
        assert!(cfg.contains("http://10.0.0.2:8765/install") && cfg.contains("0.1.42"));
        let xml = String::from_utf8(files.iter().find(|f| f.0 == "config.xml").unwrap().1.clone()).unwrap();
        assert!(xml.contains("version=\"0.1.42\"") && xml.starts_with("<?xml version=\"1.0\""));
        let wgt = package(&files, &s, &s).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(wgt)).unwrap();
        let names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().to_string()).collect();
        assert_eq!(names.first().unwrap(), "author-signature.xml");
        assert_eq!(names.last().unwrap(), "signature1.xml");
        assert_eq!(names.len(), files.len() + 2);
        let mut sig = String::new();
        std::io::Read::read_to_string(&mut z.by_name("signature1.xml").unwrap(), &mut sig).unwrap();
        assert!(sig.contains("<Reference URI=\"author-signature.xml\">") && sig.contains("role-distributor"));
    }

    #[test]
    fn reads_p12_from_p12_crate() {
        let s = fake_signer();
        let key = B64.decode(&s.key).unwrap();
        let pfx = p12::PFX::new(&s.leaf(), &key, None, "geheim", "usercertificate").unwrap();
        let back = Signer::from_p12(&pfx.to_der(), "geheim").unwrap();
        assert_eq!(back.key, s.key);
        assert_eq!(back.certs, s.certs);
        assert!(Signer::from_p12(&pfx.to_der(), "falsch").is_err());
    }

    /// A signer from a fixed seed, so a package can be compared byte for byte across versions.
    fn fixed_signer() -> Signer {
        struct Det(u64);
        impl rsa::rand_core::RngCore for Det {
            fn next_u32(&mut self) -> u32 {
                self.next_u64() as u32
            }
            fn next_u64(&mut self) -> u64 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let mut x = self.0;
                x ^= x >> 33;
                x = x.wrapping_mul(0xff51afd7ed558ccd);
                x ^ (x >> 33)
            }
            fn fill_bytes(&mut self, d: &mut [u8]) {
                for c in d.chunks_mut(8) {
                    let v = self.next_u64().to_le_bytes();
                    c.copy_from_slice(&v[..c.len()]);
                }
            }
            fn try_fill_bytes(&mut self, d: &mut [u8]) -> Result<(), rsa::rand_core::Error> {
                self.fill_bytes(d);
                Ok(())
            }
        }
        impl rsa::rand_core::CryptoRng for Det {}
        let key = RsaPrivateKey::new(&mut Det(42), 2048).unwrap();
        let mut cert = b"fixed-cert:".to_vec();
        cert.extend_from_slice(key.to_public_key().to_pkcs1_der().unwrap().as_bytes());
        Signer { key: B64.encode(key.to_pkcs8_der().unwrap().as_bytes()), certs: vec![B64.encode(&cert)] }
    }

    /// The whole .wgt, bytes included, stays the same for the same app, keys and server.
    #[test]
    fn package_bytes_unchanged() {
        use sha2::Digest;
        let s = fixed_signer();
        let wgt = package(&app_files("http://10.0.0.2:8765", "0.1.42"), &s, &s).unwrap();
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(wgt.clone())).unwrap();
        let mut entries = sha2::Sha256::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            entries.update(f.name().unwrap().as_bytes());
            entries.update((b.len() as u64).to_le_bytes());
            entries.update(&b);
        }
        // Measured with zip 2.6.1 (miniz_oxide); a change here needs a check on a real frame.
        assert_eq!(hex(&entries.finalize()), "e874d793d6a7fee708feee5f4bba3ac6ffbcbaafaf8c531a6c325f7eff5efdfd", "contents");
        assert_eq!(hex(&sha2::Sha256::digest(&wgt)), "eaa93008df2cb302be85156c5973448e3e72ea473a4bce3bfbae76951258aabc", "zip bytes");
    }

    /// Reads a .p12 made elsewhere (e.g. `openssl pkcs12 -export`, PBES2/AES):
    /// RAHMEN_TEST_P12=file RAHMEN_TEST_P12_PW=pw cargo test --release p12_file -- --ignored
    #[test]
    #[ignore]
    fn p12_file() {
        let der = std::fs::read(std::env::var("RAHMEN_TEST_P12").unwrap()).unwrap();
        let s = Signer::from_p12(&der, &std::env::var("RAHMEN_TEST_P12_PW").unwrap()).unwrap();
        println!("{} certs, {}", s.certs.len(), cert_info(&s));
        signature("A", "author", &[("x".into(), b"x".to_vec())], &s).unwrap();
    }

    /// Checks our XML against a package signed by Tizen Studio, byte for byte, and its signatures:
    /// RAHMEN_TEST_WGT=path/to/app.wgt cargo test --release tizen_studio_package -- --ignored
    #[test]
    #[ignore]
    fn tizen_studio_package() {
        use rsa::{pkcs1v15::VerifyingKey, pkcs8::DecodePublicKey, signature::Verifier};
        let data = std::fs::read(std::env::var("RAHMEN_TEST_WGT").unwrap()).unwrap();
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
        let mut files = Vec::new();
        for i in 0..z.len() {
            let mut f = z.by_index(i).unwrap();
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            files.push((f.name().unwrap().to_string(), b));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let get = |n: &str| String::from_utf8(files.iter().find(|f| f.0 == n).unwrap().1.clone()).unwrap();
        let app: Vec<_> = files.iter().filter(|f| !f.0.ends_with("signature.xml") && f.0 != "signature1.xml").cloned().collect();
        let between = |s: &str, a: &str, b: &str| -> Vec<String> { s.split(a).skip(1).map(|x| x.split(b).next().unwrap().trim().to_string()).collect() };
        for (file, id, role, signed) in [
            ("author-signature.xml", "AuthorSignature", "author", app.clone()),
            ("signature1.xml", "DistributorSignature", "distributor", {
                let mut v = vec![("author-signature.xml".to_string(), get("author-signature.xml").into_bytes())];
                v.extend(app.clone());
                v
            }),
        ] {
            let real = get(file);
            let sig = B64.decode(between(&real, "<SignatureValue>", "</SignatureValue>")[0].replace('\n', "")).unwrap();
            let certs: Vec<Vec<u8>> = between(&real, "<X509Certificate>", "</X509Certificate>").iter().map(|c| B64.decode(c.replace('\n', "")).unwrap()).collect();
            let (si, object) = signed_info(id, role, &signed);
            assert_eq!(assemble(id, &si, &sig, &certs, &object), real, "{file} differs");
            let spki = tbs_fields(&certs[0]).unwrap()[5].2.to_vec();
            let pk = rsa::RsaPublicKey::from_public_key_der(&spki).unwrap();
            let s = rsa::pkcs1v15::Signature::try_from(sig.as_slice()).unwrap();
            VerifyingKey::<Sha512>::new(pk).verify(canonical(&si).as_bytes(), &s).expect("signature");
            println!("{file}: identical, signature valid, {}", json!({"duids": duids(&certs[0]), "until": not_after(&certs[0])}));
        }
    }
}
