//! Names the build and passes the optional development defaults from `local.cfg` (not in Git)
//! to the firmware as compile-time constants.

use std::collections::HashMap;

const KEYS: [&str; 3] = ["wifi_ssid", "wifi_password", "server_url"];

fn main() {
    embuild::espidf::sysenv::output();

    for watched in ["src", "Cargo.toml", "sdkconfig.defaults", "local.cfg", "../Cargo.toml"] {
        println!("cargo:rerun-if-changed={watched}");
    }
    println!("cargo:rerun-if-env-changed=RAHMEN_FW_STAMP");

    // The firmware carries rahmen's version, and every build a number of its own on top: the
    // server offers a panel its image only when that number is higher than the panel's.
    let server = std::fs::read_to_string("../Cargo.toml").unwrap_or_default();
    let version = server
        .lines()
        .find_map(|l| l.strip_prefix("version"))
        .and_then(|l| l.split('"').nth(1))
        .unwrap_or("0.0.0")
        .to_string();
    let stamp = std::env::var("RAHMEN_FW_STAMP")
        .ok()
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).to_string());
    println!("cargo:rustc-env=RAHMEN_FW_BUILD={version}-b{stamp}");

    let text = std::fs::read_to_string("local.cfg").unwrap_or_default();
    let values: HashMap<&str, &str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect();
    for key in KEYS {
        println!("cargo:rustc-env=RAHMEN_FW_{}={}", key.to_uppercase(), values.get(key).copied().unwrap_or(""));
    }
}
