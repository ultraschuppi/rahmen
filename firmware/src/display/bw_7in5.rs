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
//!
//! Photos may come in four greys, two bits per pixel (0 black … 3 white). The two pictures then
//! hold one bit each (`planes.rs`) and the waveform makes a grey of every pair. Registers, tables
//! and the choice between them follow Seeed_GFX's four greys for the E1001 (`UC8179_Defines.h`,
//! `uc8179ProbeOtpSupport`; MIT and FreeBSD licences), and Waveshare's `EPD_7in5_V2` for the
//! waveform in the panel's memory: newer panels have one for greys there, picked by a pretended 95
//! degrees; older ones get the tables below. Both are the same at every temperature. The
//! greys have been seen to look right on one device.

use anyhow::{bail, Result};
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Input, Output, PinDriver};
use esp_idf_svc::hal::spi::SpiSingleDeviceDriver;

use super::planes::Splitter;

pub const WIDTH: usize = 800;
pub const HEIGHT: usize = 480;
/// Bits per pixel.
pub const BITS: usize = 1;
/// The most bits per pixel a frame from the server may have: four greys.
pub const FRAME_BITS: usize = 2;
/// Bytes in one row; a whole frame is `ROW_BYTES * HEIGHT` = 48 000.
pub const ROW_BYTES: usize = WIDTH * BITS / 8;

/// What a pixel's bit means, with the data polarity set in register 0x50.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Ink {
    Black = 0,
    White = 1,
}

/// One picture in the controller's memory.
const PLANE_BYTES: usize = WIDTH / 8 * HEIGHT;

/// Waveforms for four greys by register, for panels without one in their memory: 172 frames,
/// each without a direct voltage left over.
const GREY_WAVEFORMS: [(u8, [u8; 42]); 5] = [
    // VCOM
    (0x20, [
        0x00, 0x00, 0x06, 0x08, 0x07, 0x01,
        0x00, 0x06, 0x0A, 0x0B, 0x0A, 0x01,
        0x00, 0x03, 0x03, 0x00, 0x00, 0x03,
        0x00, 0x05, 0x09, 0x06, 0x06, 0x01,
        0x00, 0x02, 0x02, 0x0A, 0x0A, 0x01,
        0x00, 0x0A, 0x11, 0x06, 0x07, 0x01,
        0x00, 0x02, 0x01, 0x02, 0x01, 0x01,
    ]),
    // white
    (0x21, [
        0x15, 0x00, 0x06, 0x08, 0x07, 0x01,
        0x54, 0x06, 0x0A, 0x0B, 0x0A, 0x01,
        0x90, 0x03, 0x03, 0x00, 0x00, 0x03,
        0x2A, 0x05, 0x09, 0x06, 0x06, 0x01,
        0xAA, 0x02, 0x02, 0x0A, 0x0A, 0x01,
        0x00, 0x0A, 0x11, 0x06, 0x07, 0x01,
        0x28, 0x02, 0x01, 0x02, 0x01, 0x01,
    ]),
    // light grey
    (0x22, [
        0x2A, 0x00, 0x06, 0x08, 0x07, 0x01,
        0x59, 0x06, 0x0A, 0x0B, 0x0A, 0x01,
        0x90, 0x03, 0x03, 0x00, 0x00, 0x03,
        0x5A, 0x05, 0x09, 0x06, 0x06, 0x01,
        0xA8, 0x02, 0x02, 0x0A, 0x0A, 0x01,
        0x45, 0x0A, 0x11, 0x06, 0x07, 0x01,
        0xA8, 0x02, 0x01, 0x02, 0x01, 0x01,
    ]),
    // dark grey
    (0x23, [
        0x16, 0x00, 0x06, 0x08, 0x07, 0x01,
        0xA0, 0x06, 0x0A, 0x0B, 0x0A, 0x01,
        0x90, 0x03, 0x03, 0x00, 0x00, 0x03,
        0x99, 0x05, 0x09, 0x06, 0x06, 0x01,
        0xA0, 0x02, 0x02, 0x0A, 0x0A, 0x01,
        0x40, 0x0A, 0x11, 0x06, 0x07, 0x01,
        0x20, 0x02, 0x01, 0x02, 0x01, 0x01,
    ]),
    // black
    (0x24, [
        0x26, 0x00, 0x06, 0x08, 0x07, 0x01,
        0x6A, 0x06, 0x0A, 0x0B, 0x0A, 0x01,
        0x90, 0x03, 0x03, 0x00, 0x00, 0x03,
        0x65, 0x05, 0x09, 0x06, 0x06, 0x01,
        0x50, 0x02, 0x02, 0x0A, 0x0A, 0x01,
        0x10, 0x0A, 0x11, 0x06, 0x07, 0x01,
        0x10, 0x02, 0x01, 0x02, 0x01, 0x01,
    ]),
];

/// Where newer panels say, with a 1, that their memory has the waveform for greys: one byte for
/// each of the two banks (counted from the start of what command 0xA2 reads).
const GREY_FLAGS: [usize; 2] = [0x0BE3, 0x17E3];

/// Far longer than a full refresh takes; the panel is not answering then.
const BUSY_TIMEOUT_MS: u32 = 30_000;

pub struct Epd<'d> {
    spi: SpiSingleDeviceDriver<'d>,
    dc: PinDriver<'d, Output>,
    rst: PinDriver<'d, Output>,
    busy: PinDriver<'d, Input>,
    /// The high voltages are on (between power on and power off).
    powered: bool,
    /// The frame being sent has four greys.
    grey: Option<Splitter>,
    /// The new picture of a grey frame, kept until the old one is through: they arrive mixed.
    plane: Vec<u8>,
}

impl<'d> Epd<'d> {
    pub fn new(
        spi: SpiSingleDeviceDriver<'d>,
        dc: PinDriver<'d, Output>,
        rst: PinDriver<'d, Output>,
        busy: PinDriver<'d, Input>,
    ) -> Self {
        Epd { spi, dc, rst, busy, powered: false, grey: None, plane: Vec::new() }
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

    fn reset(&mut self) -> Result<()> {
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.rst.set_low()?;
        FreeRtos::delay_ms(10);
        self.rst.set_high()?;
        FreeRtos::delay_ms(20);
        self.powered = false;
        self.wait_idle("reset")
    }

    /// Whether the panel's memory has a waveform for greys. Only a clear 1 counts: a panel that
    /// does not answer gets the tables.
    fn has_grey_waveform(&mut self) -> Result<bool> {
        self.command(0xA2, &[])?; // read the memory
        self.dc.set_high()?;
        let mut buf = [0u8; 64];
        let (mut at, mut found) = (0, false);
        while at <= GREY_FLAGS[1] {
            self.spi.read(&mut buf)?;
            found |= GREY_FLAGS.iter().any(|f| (at..at + buf.len()).contains(f) && buf[f - at] == 1);
            at += buf.len();
        }
        Ok(found)
    }

    /// Whether the panel is ready for frames of [`FRAME_BITS`]: takes the memory for them.
    pub fn takes_frame_bits(&mut self) -> bool {
        let ready = self.plane.try_reserve_exact(PLANE_BYTES).is_ok();
        if !ready {
            log::warn!("panel: no memory for greys, asking for black and white");
        }
        ready
    }

    /// Wakes the panel and starts a frame from the server with `bits` per pixel; follow with
    /// [`Epd::write`] and [`Epd::refresh`].
    pub fn begin(&mut self, bits: usize) -> Result<()> {
        if bits == BITS {
            self.plane = Vec::new();
            self.init()?;
            return self.start_frame();
        }
        self.init_grey()?;
        self.plane.clear();
        self.grey = Some(Splitter::default());
        self.command(0x10, &[])?; // the old picture first, as it arrives
        self.dc.set_high()?;
        Ok(())
    }

    /// Reset and register setup for four greys.
    fn init_grey(&mut self) -> Result<()> {
        self.reset()?;
        let own = self.has_grey_waveform().unwrap_or_else(|e| {
            log::warn!("panel: reading its memory: {e}");
            false
        });
        log::info!("panel: greys by {}", if own { "its own waveform" } else { "our tables" });
        self.reset()?;
        if own {
            self.command(0x01, &[0x07, 0x07, 0x3F, 0x3F])?; // power setting: ±20 V gate, ±15 V source
            self.command(0x06, &[0x27, 0x27, 0x18, 0x17])?; // booster soft start
        } else {
            self.command(0x01, &[0x07, 0x17, 0x3F, 0x3F, 0x07])?;
            self.command(0x30, &[0x06])?; // frame rate
            self.command(0x82, &[0x12])?; // VCOM voltage
            self.command(0x06, &[0x27, 0x27, 0x28, 0x17])?;
        }
        self.powered = true;
        self.command(0x04, &[])?; // power on
        self.wait_idle("power on")?;
        self.command(0x61, &[0x03, 0x20, 0x01, 0xE0])?; // resolution 800×480
        self.command(0x50, &[0xA9, 0x07])?; // data polarity (1 = white), border left alone, VCOM interval
        if own {
            self.command(0x00, &[0x1F])?; // panel setting: waveforms from its memory
            self.command(0xE0, &[0x02])?; // the temperature is given,
            self.command(0xE5, &[0x5F])?; // and stands for greys
        } else {
            self.command(0x00, &[0x3F])?; // panel setting: waveforms by register
            self.command(0xE3, &[0x88])?; // power saving
            self.command(0x52, &[0x00])?; // VCOM at the end
            for (register, table) in &GREY_WAVEFORMS {
                self.command(*register, table)?;
            }
        }
        Ok(())
    }

    /// Hardware reset and register setup for black and white. Needed after power-up and after
    /// [`Epd::sleep`].
    pub fn init(&mut self) -> Result<()> {
        self.grey = None;
        self.reset()?;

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

    /// Starts a black and white frame; follow with [`Epd::write`] for all 48 000 bytes, then [`Epd::refresh`].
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
        let Some(splitter) = &mut self.grey else {
            self.spi.write(data)?;
            return Ok(());
        };
        let mut old = Vec::with_capacity(data.len() / 2 + 1);
        splitter.feed(data, &mut self.plane, &mut old);
        if !old.is_empty() {
            self.spi.write(&old)?;
        }
        Ok(())
    }

    /// Shows the frame that was sent.
    pub fn refresh(&mut self) -> Result<()> {
        if self.grey.take().is_some() {
            let plane = core::mem::take(&mut self.plane);
            self.command(0x13, &plane)?; // the new picture
        } else {
            self.command(0xE0, &[0x00])?; // the temperature is measured, not given
            self.command(0x41, &[0x00])?; // by the sensor inside the controller
        }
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
