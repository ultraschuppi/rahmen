//! Driver for the 7.3" Spectra 6 panel (800×480, six inks), as built into the reTerminal E1002.
//!
//! The panel takes one full frame at a time: 4 bits per pixel, two pixels per byte, left pixel in
//! the high nibble. A refresh takes roughly 20–30 s and cannot be partial. BUSY is low while the
//! controller works. The register values follow the reference sequence for this panel type
//! (as in Waveshare's 7.3" e-Paper (E) and GxEPD2's GDEP073E01 drivers).

use anyhow::{bail, Result};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Input, Output, PinDriver};
use esp_idf_svc::hal::spi::SpiSingleDeviceDriver;

pub const WIDTH: usize = 800;
pub const HEIGHT: usize = 480;
/// Bits per pixel.
pub const BITS: usize = 4;
/// The most bits per pixel a frame from the server may have: there is only the one format.
pub const FRAME_BITS: usize = BITS;
/// Bytes in one row; a whole frame is `ROW_BYTES * HEIGHT` = 192 000.
pub const ROW_BYTES: usize = WIDTH * BITS / 8;

/// Codes the panel understands, one per pixel nibble.
#[allow(dead_code)]
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Ink {
    Black = 0x0,
    White = 0x1,
    Yellow = 0x2,
    Red = 0x3,
    Blue = 0x5,
    Green = 0x6,
}

/// A full refresh has never taken this long; longer means the panel is not answering.
const BUSY_TIMEOUT_MS: u32 = 60_000;

pub struct Epd<'d> {
    spi: SpiSingleDeviceDriver<'d>,
    dc: PinDriver<'d, Output>,
    rst: PinDriver<'d, Output>,
    busy: PinDriver<'d, Input>,
}

impl<'d> Epd<'d> {
    pub fn new(
        spi: SpiSingleDeviceDriver<'d>,
        dc: PinDriver<'d, Output>,
        rst: PinDriver<'d, Output>,
        busy: PinDriver<'d, Input>,
    ) -> Self {
        Epd { spi, dc, rst, busy }
    }

    fn command(&mut self, cmd: u8, data: &[u8]) -> Result<()> {
        self.dc.set_low()?;
        self.spi.write(&[cmd])?;
        if !data.is_empty() {
            self.dc.set_high()?;
            self.spi.write(data)?;
        }
        Ok(())
    }

    fn wait_idle(&mut self, what: &str) -> Result<()> {
        let mut waited = 0;
        while self.busy.is_low() {
            if waited >= BUSY_TIMEOUT_MS {
                bail!("panel still busy after {} s ({what})", BUSY_TIMEOUT_MS / 1000);
            }
            FreeRtos::delay_ms(10);
            waited += 10;
        }
        log::info!("panel: {what} took {waited} ms");
        Ok(())
    }

    /// Hardware reset and register setup. Needed after power-up and after [`Epd::sleep`].
    pub fn init(&mut self) -> Result<()> {
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.rst.set_low()?;
        FreeRtos::delay_ms(2);
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.wait_idle("reset")?;
        FreeRtos::delay_ms(30);

        self.command(0xAA, &[0x49, 0x55, 0x20, 0x08, 0x09, 0x18])?; // unlock vendor commands
        self.command(0x01, &[0x3F])?; // power setting
        self.command(0x00, &[0x5F, 0x69])?; // panel setting
        self.command(0x03, &[0x00, 0x54, 0x00, 0x44])?; // power-off sequence
        self.command(0x05, &[0x40, 0x1F, 0x1F, 0x2C])?; // booster soft start 1
        self.command(0x06, &[0x6F, 0x1F, 0x17, 0x49])?; // booster soft start 2
        self.command(0x08, &[0x6F, 0x1F, 0x1F, 0x22])?; // booster soft start 3
        self.command(0x30, &[0x03])?; // PLL
        self.command(0x50, &[0x3F])?; // VCOM and data interval
        self.command(0x60, &[0x02, 0x00])?; // gate/source timing
        self.command(0x61, &[0x03, 0x20, 0x01, 0xE0])?; // resolution 800×480
        self.command(0x84, &[0x01])?;
        self.command(0xE3, &[0x2F])?; // power saving
        self.command(0x04, &[])?; // power on
        self.wait_idle("power on")
    }

    /// Whether the panel is ready for frames of [`FRAME_BITS`].
    pub fn takes_frame_bits(&mut self) -> bool {
        true
    }

    /// Wakes the panel and starts a frame from the server.
    pub fn begin(&mut self, _bits: usize) -> Result<()> {
        self.init()?;
        self.start_frame()
    }

    /// Starts a frame; follow with [`Epd::write`] for all 192 000 bytes, then [`Epd::refresh`].
    pub fn start_frame(&mut self) -> Result<()> {
        self.command(0x10, &[])?; // start data transmission
        self.dc.set_high()?;
        Ok(())
    }

    /// Sends the next bytes of the frame started with [`Epd::start_frame`].
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.spi.write(data)?;
        Ok(())
    }

    /// Shows the frame that was sent. Takes about 27 s.
    pub fn refresh(&mut self) -> Result<()> {
        self.command(0x04, &[])?; // power on
        self.wait_idle("power on")?;
        self.command(0x06, &[0x6F, 0x1F, 0x17, 0x49])?;
        self.command(0x12, &[0x00])?; // refresh
        self.wait_idle("refresh")?;
        self.command(0x02, &[0x00])?; // power off
        self.wait_idle("power off")
    }

    /// Sends a frame row by row (`row(y, buf)` fills one row of [`ROW_BYTES`]) and refreshes.
    pub fn show(&mut self, mut row: impl FnMut(usize, &mut [u8])) -> Result<()> {
        let mut buf = [0u8; ROW_BYTES];
        self.start_frame()?;
        for y in 0..HEIGHT {
            row(y, &mut buf);
            self.write(&buf)?;
        }
        self.refresh()
    }

    /// Deep sleep of the panel controller; only [`Epd::init`] wakes it. The picture stays.
    pub fn sleep(&mut self) -> Result<()> {
        self.command(0x07, &[0xA5])
    }
}
