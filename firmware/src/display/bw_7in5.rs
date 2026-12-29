//! Driver for the 7.5" black and white panel GDEY075T7 (800×480, controller UC8179), as built
//! into the reTerminal E1001.
//!
//! One bit per pixel, eight pixels per byte, left pixel in the highest bit, 1 = white. A full
//! refresh takes a few seconds and flashes. BUSY is low while the controller works. Registers
//! and their order follow GxEPD2's `GxEPD2_750_GDEY075T7` (full update, the driver Seeed's own
//! E1001 example uses): waveforms from the controller's memory, chosen by its temperature sensor
//! (not GxEPD2's shorter update at a pretended 90 degrees, which leaves more of the old picture).
//!
//! The controller holds two pictures, the old one (command 0x10) and the new one (0x13), and
//! picks the waveform of a pixel by both. It forgets them in its deep sleep, so the old one is
//! filled with zeros before every picture, as GxEPD2 does before its first full update.

use anyhow::{bail, Result};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Input, Output, PinDriver};
use esp_idf_svc::hal::spi::SpiSingleDeviceDriver;

pub const WIDTH: usize = 800;
pub const HEIGHT: usize = 480;
/// Bits per pixel.
pub const BITS: usize = 1;
/// Bytes in one row; a whole frame is `ROW_BYTES * HEIGHT` = 48 000.
pub const ROW_BYTES: usize = WIDTH * BITS / 8;

/// What a pixel's bit means, with the data polarity set in register 0x50.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Ink {
    Black = 0,
    White = 1,
}

/// Far longer than a full refresh takes; the panel is not answering then.
const BUSY_TIMEOUT_MS: u32 = 30_000;

pub struct Epd<'d> {
    spi: SpiSingleDeviceDriver<'d>,
    dc: PinDriver<'d, Output>,
    rst: PinDriver<'d, Output>,
    busy: PinDriver<'d, Input>,
    /// The high voltages are on (between power on and power off).
    powered: bool,
}

impl<'d> Epd<'d> {
    pub fn new(
        spi: SpiSingleDeviceDriver<'d>,
        dc: PinDriver<'d, Output>,
        rst: PinDriver<'d, Output>,
        busy: PinDriver<'d, Input>,
    ) -> Self {
        Epd { spi, dc, rst, busy, powered: false }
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
        // BUSY needs a moment to go low after a command.
        FreeRtos::delay_ms(10);
        let mut waited = 10;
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

    fn power_off(&mut self) -> Result<()> {
        if !self.powered {
            return Ok(());
        }
        // Said once, also when the panel does not answer: no second wait for it.
        self.powered = false;
        self.command(0x02, &[])?;
        self.wait_idle("power off")
    }

    /// Hardware reset and register setup. Needed after power-up and after [`Epd::sleep`].
    pub fn init(&mut self) -> Result<()> {
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.rst.set_low()?;
        FreeRtos::delay_ms(10);
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.powered = false;
        self.wait_idle("reset")?;

        self.command(0x00, &[0x1F])?; // panel setting: black/white, waveforms from its memory
        self.command(0x01, &[0x07, 0x07, 0x3F, 0x3F, 0x09])?; // power setting: ±20 V gate, ±15 V source
        self.command(0x06, &[0x17, 0x17, 0x28, 0x17])?; // booster soft start
        self.command(0x61, &[0x03, 0x20, 0x01, 0xE0])?; // resolution 800×480
        self.command(0x15, &[0x00])?; // one SPI data line
        self.command(0x50, &[0x29, 0x07])?; // data polarity (1 = white), border, VCOM interval
        self.command(0x60, &[0x22])?; // gate/source timing
        self.command(0xE3, &[0x22])?; // power saving
        self.powered = true;
        self.command(0x04, &[])?; // power on
        self.wait_idle("power on")
    }

    /// Starts a frame; follow with [`Epd::write`] for all 48 000 bytes, then [`Epd::refresh`].
    pub fn start_frame(&mut self) -> Result<()> {
        self.command(0x10, &[])?; // the old picture
        self.dc.set_high()?;
        for _ in 0..HEIGHT {
            self.spi.write(&[0u8; ROW_BYTES])?;
        }
        self.command(0x13, &[])?; // the new picture
        self.dc.set_high()?;
        Ok(())
    }

    /// Sends the next bytes of the frame started with [`Epd::start_frame`].
    pub fn write(&mut self, data: &[u8]) -> Result<()> {
        self.spi.write(data)?;
        Ok(())
    }

    /// Shows the frame that was sent.
    pub fn refresh(&mut self) -> Result<()> {
        self.command(0xE0, &[0x00])?; // the temperature is measured, not given
        self.command(0x41, &[0x00])?; // by the sensor inside the controller
        self.command(0x12, &[])?; // refresh
        self.wait_idle("refresh")?;
        self.power_off()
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
        self.power_off()?;
        self.command(0x07, &[0xA5])
    }
}

/// A frame that broke off (the network went away) must not leave the high voltages on while
/// the device sleeps.
impl Drop for Epd<'_> {
    fn drop(&mut self) {
        if self.powered {
            let _ = self.sleep();
        }
    }
}
