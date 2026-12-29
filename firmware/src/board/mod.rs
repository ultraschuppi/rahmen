//! The part of the firmware that knows the hardware: which pins, which display, how the battery
//! is measured, which button wakes the device. Everything else is the same for every board.
//!
//! A board is a module here, chosen by a cargo feature of the same name. It provides:
//!
//! - `KIND`: how the board is spelled towards the server (an entry in the server's `panels.rs`)
//! - `NAME`: what a person calls it, `ID_PREFIX`: start of the device id
//! - `WAKE_PIN`: the RTC GPIO whose button wakes the device from deep sleep (low = pressed)
//! - `HINT_SETUP`, `HINT_RETRY`: how to get into setup and how to try again, for the panel's texts
//! - `Panel`: its display driver (see `display/`), with `WIDTH`, `HEIGHT`, `BITS` (per
//!   pixel), `FRAME_BITS` (the most a frame from the server may have), `Ink`
//! - `Serial`: the line a computer is plugged into, with `open()` returning a `UartDriver`
//! - `Light`: the light that is on while the device is awake, with `set(on)`
//! - `take()`: claims the peripherals and returns the [`Hardware`]

#[cfg(any(feature = "seeed_e1001", feature = "seeed_e1002"))]
mod seeed_e100x;

#[cfg(feature = "seeed_e1001")]
mod seeed_e1001;
#[cfg(feature = "seeed_e1001")]
pub use seeed_e1001::*;

#[cfg(feature = "seeed_e1002")]
mod seeed_e1002;
#[cfg(feature = "seeed_e1002")]
pub use seeed_e1002::*;

#[cfg(not(any(feature = "seeed_e1001", feature = "seeed_e1002")))]
compile_error!("choose a board: build with --features <board>, see firmware/README.md");

use esp_idf_svc::hal::modem::Modem;

/// What a board hands to the common part.
pub struct Hardware {
    pub panel: Panel,
    pub modem: Modem<'static>,
    /// The serial line a computer is plugged into, for setup over USB (`improv.rs`).
    /// Opened only for setup: taking the line over disturbs the log for a moment.
    pub serial: Option<Serial>,
    /// Millivolts of the battery, measured at start.
    pub battery_mv: u32,
    /// The person asked for setup mode while the device started.
    pub setup_wanted: bool,
    /// The light that says the device is awake and busy; on from the start.
    pub light: Light,
}
