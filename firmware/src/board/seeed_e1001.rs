//! Seeed reTerminal E1001: 7.5" black and white e-paper (800×480).

pub use super::seeed_e100x::*;
pub use crate::display::bw_7in5::{Ink, BITS, HEIGHT, ROW_BYTES, WIDTH};

pub type Panel = crate::display::bw_7in5::Epd<'static>;

pub const KIND: &str = "seeed_e1001";
pub const NAME: &str = "reTerminal E1001";
pub const ID_PREFIX: &str = "e1001";
