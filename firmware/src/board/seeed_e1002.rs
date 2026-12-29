//! Seeed reTerminal E1002: 7.3" Spectra 6 e-paper (800×480).

pub use super::seeed_e100x::*;
pub use crate::display::spectra6_7in3::{Ink, BITS, HEIGHT, ROW_BYTES, WIDTH};

pub type Panel = crate::display::spectra6_7in3::Epd<'static>;

pub const KIND: &str = "seeed_e1002";
pub const NAME: &str = "reTerminal E1002";
pub const ID_PREFIX: &str = "e1002";
