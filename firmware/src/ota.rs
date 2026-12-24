//! Updates over the air: the server names a build in `X-Firmware`, the panel downloads it into
//! the other firmware slot and restarts into it. A new firmware is kept only once it reached the
//! server ([`confirm_running`]); until then any restart puts the previous one back.

use std::convert::Infallible;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use esp_idf_svc::http::client::{Configuration as HttpConfig, EspHttpConnection};
use esp_idf_svc::http::Method;
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::sys;

use crate::config::Store;

/// The build name as plain text in the image, where the server looks for it.
/// Must match `MARKER` in the server's `src/firmware.rs`.
#[used]
static BUILD_MARKER: &str = concat!("rahmen-fw-build:", env!("RAHMEN_FW_BUILD"), "\0");
const MARKER_LEN: usize = "rahmen-fw-build:".len();

/// Name of the running build, e.g. `0.6.1-b1766500000`.
pub fn build() -> &'static str {
    &BUILD_MARKER[MARKER_LEN..BUILD_MARKER.len() - 1]
}

/// Tells the bootloader to keep the running firmware. Does nothing when it is kept already.
pub fn confirm_running() {
    if let Err(e) = EspOta::new().and_then(|mut ota| ota.mark_running_slot_valid()) {
        log::warn!("could not confirm the running firmware: {e}");
    }
}

/// Downloads the offered build, writes it to the other slot and restarts into it.
/// Returns only when that failed; the running firmware is then untouched.
pub fn install(server: &str, id: &str, token: &str, offered: &str, store: &Store) -> Result<Infallible> {
    log::info!("update: installing {offered} (running {})", build());
    let mut http = EspHttpConnection::new(&HttpConfig { timeout: Some(Duration::from_secs(30)), ..Default::default() })?;
    let bearer = format!("Bearer {token}");
    http.initiate_request(Method::Get, &format!("{server}/api/v1/device/{id}/firmware"), &[("Authorization", bearer.as_str())])
        .context("asking for the firmware")?;
    http.initiate_response().context("asking for the firmware")?;
    if http.status() != 200 {
        bail!("server answered {} for the firmware", http.status());
    }

    let mut ota = EspOta::new()?;
    let mut update = ota.initiate_update()?;
    let mut buf = [0u8; 4096];
    let mut total = 0;
    let written = loop {
        match http.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                if let Err(e) = update.write(&buf[..n]) {
                    break Err(anyhow::Error::from(e).context("writing the firmware"));
                }
                total += n;
            }
            Err(e) => break Err(anyhow::Error::from(e).context("downloading the firmware")),
        }
    };
    if let Err(e) = written {
        let _ = update.abort();
        return Err(e);
    }
    // Checks the image and makes its slot the one to start from.
    update.complete().context("the downloaded firmware is not valid")?;
    // Remember it, so a build that does not survive its first start is not installed in a loop.
    store.set_tried_firmware(offered)?;
    log::info!("update: {total} bytes written, restarting");
    unsafe { sys::esp_restart() }
}
