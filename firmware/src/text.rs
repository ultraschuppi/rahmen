//! Plain text for the panel, for the few things the device has to say without a server.
//!
//! Drawn black on white into a half-resolution bitmap and doubled when sent, which gives
//! 20×40 pixel letters: 40 per line, 12 lines on an 800×480 panel. A page can carry a QR code
//! in its top right corner; the first six lines then have room for 26 letters.

use core::convert::Infallible;

use embedded_graphics::mono_font::ascii::FONT_10X20;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::text::Text;

use crate::board::{Ink, BITS, HEIGHT, WIDTH};

const W: usize = WIDTH / 2;
const H: usize = HEIGHT / 2;
const LINE_HEIGHT: i32 = 20;
const MARGIN: i32 = 10;

pub struct Page {
    /// One bit per pixel, set = black.
    bits: Vec<u8>,
}

impl Page {
    /// Lays out the lines from the top; an empty line is a gap.
    pub fn new(lines: &[&str]) -> Self {
        let mut page = Page { bits: vec![0; W * H / 8] };
        let style = MonoTextStyle::new(&FONT_10X20, BinaryColor::On);
        for (i, line) in lines.iter().enumerate() {
            // The position is the baseline of the line.
            let y = MARGIN + LINE_HEIGHT * i as i32 + 15;
            let _ = Text::new(line, Point::new(MARGIN, y), style).draw(&mut page);
        }
        page
    }

    /// The same with a QR code of `code` in the top right corner (for a phone's camera).
    pub fn with_code(lines: &[&str], code: &str) -> Self {
        let mut page = Page::new(lines);
        if let Ok(qr) = qrcodegen::QrCode::encode_text(code, qrcodegen::QrCodeEcc::Medium) {
            // Three page pixels a module (six on the panel), a quiet zone around it.
            let (scale, n) = (3, qr.size());
            let left = W as i32 - MARGIN - n * scale;
            for y in 0..n * scale {
                for x in 0..n * scale {
                    if qr.get_module(x / scale, y / scale) {
                        let bit = (MARGIN + y) as usize * W + (left + x) as usize;
                        page.bits[bit / 8] |= 0x80 >> (bit % 8);
                    }
                }
            }
        }
        page
    }

    /// Fills one row of the panel; for [`crate::board::Panel::show`].
    pub fn row(&self, y: usize, row: &mut [u8]) {
        let line = (y / 2) * W;
        row.fill(0);
        for x in 0..WIDTH {
            // Two panel pixels are one pixel of the page.
            let bit = line + x / 2;
            let ink = if self.bits[bit / 8] & (0x80 >> (bit % 8)) != 0 { Ink::Black } else { Ink::White } as u8;
            // `BITS` per pixel, the leftmost pixel in the highest bits.
            let at = x * BITS;
            row[at / 8] |= ink << (8 - BITS - at % 8);
        }
    }
}

impl OriginDimensions for Page {
    fn size(&self) -> Size {
        Size::new(W as u32, H as u32)
    }
}

impl DrawTarget for Page {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(&mut self, pixels: I) -> Result<(), Infallible> {
        for Pixel(p, color) in pixels {
            if color.is_on() && (0..W as i32).contains(&p.x) && (0..H as i32).contains(&p.y) {
                let bit = p.y as usize * W + p.x as usize;
                self.bits[bit / 8] |= 0x80 >> (bit % 8);
            }
        }
        Ok(())
    }
}
