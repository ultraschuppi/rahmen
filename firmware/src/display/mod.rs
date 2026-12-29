//! Display drivers. A board picks one and re-exports it as its `Panel`.

#[cfg(feature = "seeed_e1001")]
pub mod bw_7in5;
#[cfg(feature = "seeed_e1001")]
mod planes;
#[cfg(feature = "seeed_e1002")]
pub mod spectra6_7in3;
