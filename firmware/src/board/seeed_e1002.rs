//! Seeed reTerminal E1002: 7.3" Spectra 6 e-paper (800×480).

use esp_idf_svc::hal::spi::config::Duplex;

pub use super::seeed_e100x::*;
pub use crate::display::spectra6_7in3::{Ink, BITS, FRAME_BITS, HEIGHT, WIDTH};

pub(super) const PANEL_BUS: Duplex = Duplex::Full;

pub type Panel = crate::display::spectra6_7in3::Epd<'static>;

pub const KIND: &str = "seeed_e1002";
pub const NAME: &str = "reTerminal E1002";
pub const ID_PREFIX: &str = "e1002";
