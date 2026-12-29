//! The inks a panel has. The large frame and the reTerminal E1002 are Spectra 6 (six inks);
//! other small panels may have only black and white. Everything that turns a picture into
//! ink indices or bytes asks the panel's set: its colours, the controller's code for each,
//! how many bits a pixel takes and how often the panel may change.
//!
//! In every set index 0 is black and 1 is white.

use crate::settings::{MEASURED, PURE};

pub struct InkSet {
    pub key: &'static str,
    /// What is sent: the pure colours, in index order.
    pub pure: &'static [[u8; 3]],
    /// What the inks look like on the panel; dithering is done against these.
    pub measured: &'static [[u8; 3]],
    /// What the display controller calls each index.
    pub codes: &'static [u8],
    /// Bits per pixel in the frame the firmware gets: 4, 2 (four greys) or 1.
    pub bits: u8,
    /// The shortest time between two looks of a page, in minutes: a colour change takes long.
    pub min_every: u32,
    /// On mains power (#52): the shortest time between two new pictures the household may choose,
    /// in minutes. Spectra 6: the panel maker recommends at least 180 s between refreshes
    /// (Waveshare's manual for the 7.3" E6 panel); a documented harm below that was not found.
    pub min_redraw: u32,
    /// Only greys: drawn with fills instead of colours, quantized by luminance, sent as a grey PNG.
    pub grey: bool,
    /// What tiles draw a meaning with.
    pub look: Look,
}

/// Black, white, yellow, red, blue, green.
pub const SPECTRA6: InkSet = InkSet { key: "spectra6", pure: &PURE, measured: &MEASURED, codes: &[0, 1, 2, 3, 5, 6], bits: 4, min_every: 5, min_redraw: 3, grey: false, look: COLOURS };

/// Black and white (UC8179 class, 7.5" 800×480): the picture address preset (#42), and the reTerminal E1001 (#31).
/// The codes are what the firmware's driver (`firmware/src/display/bw_7in5.rs`) sends on: 1 is white.
pub const BW: InkSet = InkSet { key: "bw", pure: &[[0, 0, 0], [255, 255, 255]], measured: &[[30, 30, 30], [225, 225, 220]], codes: &[0, 1], bits: 1, min_every: 1, min_redraw: 1, grey: true, look: FILLS };

/// Four greys on the same panel, for photos (#31): black, white, dark, light. The codes are the
/// brightness 0…3; the firmware's driver sends their high bit as the controller's new picture and
/// the low one as the old. They look right on one device, but how dark the two greys come out has not
/// been measured: evenly between black and white is assumed.
pub const GREY4: InkSet = InkSet {
    key: "grey4",
    pure: &[[0; 3], [255; 3], [85; 3], [170; 3]],
    measured: &[[30, 30, 30], [225, 225, 220], [95; 3], [160; 3]],
    codes: &[0, 3, 1, 2],
    bits: 2,
    min_every: 1,
    min_redraw: 1,
    grey: true,
    look: FILLS,
};

/// Sixteen greys, black and white first as in every set, then the 14 between them (17, 34 … 238):
/// a Kindle behind a picture address (#46). Not measured, so dithering is against the pure greys.
pub const GREY16: InkSet = InkSet { key: "grey16", pure: &GREYS, measured: &GREYS, codes: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], bits: 4, min_every: 1, min_redraw: 1, grey: true, look: GREY_FILLS };

const GREYS: [[u8; 3]; 16] = {
    let mut g = [[0u8; 3]; 16];
    g[1] = [255; 3];
    let mut i = 2;
    while i < 16 {
        let v = ((i - 1) * 17) as u8;
        g[i] = [v; 3];
        i += 1;
    }
    g
};

/// How a mark shows a meaning: on Spectra 6 by its colour, on black and white by its fill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fill {
    Solid,
    Hatched,
    Outline,
    /// The left half filled: busy on black and white, apart from hatched at a glance (#51).
    Half,
}

/// The colours tiles draw with, by what they mean, for one ink set. A meaning never rests on
/// colour alone: the status word or the arrow stands beside it.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub black: [u8; 3],
    pub white: [u8; 3],
    pub good: [u8; 3],
    pub warn: [u8; 3],
    pub bad: [u8; 3],
    /// Something running (#51).
    pub busy: [u8; 3],
    /// Bars of the course, "+ 3 more".
    pub accent: [u8; 3],
    /// A tile that has not been updated for long.
    pub stale: [u8; 3],
    pub good_fill: Fill,
    pub warn_fill: Fill,
    pub bad_fill: Fill,
    pub busy_fill: Fill,
}

/// Spectra 6: a meaning by its colour.
const COLOURS: Look = {
    let [black, white, yellow, red, blue, green] = PURE;
    Look { black, white, good: green, warn: yellow, bad: red, busy: blue, accent: blue, stale: red, good_fill: Fill::Solid, warn_fill: Fill::Solid, bad_fill: Fill::Solid, busy_fill: Fill::Solid }
};

/// Black and white: a meaning by its fill.
const FILLS: Look = {
    let (black, white) = ([0; 3], [255; 3]);
    Look { black, white, good: black, warn: black, bad: black, busy: black, accent: black, stale: black, good_fill: Fill::Outline, warn_fill: Fill::Hatched, bad_fill: Fill::Solid, busy_fill: Fill::Half }
};

/// The same with greys: the bars are a mid grey.
const GREY_FILLS: Look = Look { accent: [119; 3], ..FILLS };

impl InkSet {
    pub fn look(&self) -> Look {
        self.look
    }

    /// RGB → ink indices for this set. A set without colours is dithered by brightness alone: with
    /// an error per colour channel, a strong red ends up all black and a strong green all white,
    /// because the error of a channel that is already at its end is cut off.
    pub fn quantize(&self, img: &image::RgbImage, measured: &[[u8; 3]], dither: bool) -> image::GrayImage {
        if self.grey {
            crate::render::quantize_grey(img, measured, dither)
        } else {
            crate::render::quantize(img, measured, dither)
        }
    }

    /// Whether the frame format holds this set: a code per ink, pixels that fill a byte evenly,
    /// and no code that would run into its neighbour's bits.
    pub(crate) fn fits(&self) -> bool {
        self.codes.len() == self.pure.len() && self.measured.len() == self.pure.len() && matches!(self.bits, 1 | 2 | 4 | 8) && self.codes.iter().all(|c| (*c as u32) < 1 << self.bits)
    }

    /// Pixels per byte in the frame.
    fn per_byte(&self) -> u32 {
        8 / self.bits as u32
    }

    /// The frame's length for a panel of w×h.
    pub fn frame_len(&self, w: u32, h: u32) -> usize {
        (w.div_ceil(self.per_byte()) * h) as usize
    }

    /// Ink indices → the controller's codes, `8 / bits` pixels per byte, the leftmost pixel in the
    /// highest bits, rows top to bottom (a row starts on a new byte).
    pub fn pack(&self, idx: &image::GrayImage) -> Vec<u8> {
        let (w, h) = idx.dimensions();
        let (n, bits) = (self.per_byte(), self.bits as u32);
        debug_assert!(self.fits(), "{}: codes, inks and bits per pixel do not go together", self.key);
        let last = self.codes.len() - 1;
        let mut out = Vec::with_capacity(self.frame_len(w, h));
        for y in 0..h {
            for x0 in (0..w).step_by(n as usize) {
                let mut b = 0u8;
                for k in 0..n {
                    let x = x0 + k;
                    // a short last byte is filled with white
                    let i = if x < w { (idx.get_pixel(x, y)[0] as usize).min(last) } else { 1 };
                    b |= self.codes[i] << (8 - bits * (k + 1));
                }
                out.push(b);
            }
        }
        out
    }

    /// The inverse of `pack`, for previews; a missing byte reads as white.
    pub fn unpack(&self, frame: &[u8], w: u32, h: u32) -> image::GrayImage {
        let (n, bits) = (self.per_byte(), self.bits as u32);
        let row = w.div_ceil(n);
        let mask = ((1u16 << bits) - 1) as u8;
        let white = self.codes[1];
        image::GrayImage::from_fn(w, h, |x, y| {
            let code = match frame.get((y * row + x / n) as usize) {
                Some(b) => (b >> (8 - bits * (x % n + 1))) & mask,
                None => white,
            };
            image::Luma([self.codes.iter().position(|c| *c == code).unwrap_or(1) as u8])
        })
    }
}

/// The firmware's own code for the two pictures of the controller, run by the tests on a frame made
/// here. Not inside `tests`: Linux wants every folder of the path to exist, `src/inks/tests` does not.
#[cfg(test)]
#[path = "../firmware/src/display/planes.rs"]
mod planes;

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(w: u32, h: u32, inks: u8) -> image::GrayImage {
        image::GrayImage::from_fn(w, h, |x, y| image::Luma([((x * 7 + y * 3) % inks as u32) as u8]))
    }

    #[test]
    fn frames_round_trip_for_every_set() {
        for set in [&SPECTRA6, &BW, &GREY4] {
            for (w, h) in [(800, 480), (13, 5)] {
                let idx = pattern(w, h, set.pure.len() as u8);
                let frame = set.pack(&idx);
                assert_eq!(frame.len(), set.frame_len(w, h), "{} {w}×{h}", set.key);
                assert_eq!(set.unpack(&frame, w, h), idx, "{} {w}×{h}", set.key);
            }
        }
        assert_eq!(SPECTRA6.frame_len(800, 480), 192_000);
        assert_eq!(BW.frame_len(800, 480), 48_000);
        assert_eq!(GREY4.frame_len(800, 480), 96_000);
    }

    #[test]
    fn every_panels_inks_fit_its_frame() {
        for p in crate::panels::ALL.into_iter().flat_map(|p| [Some(p), p.grey]).flatten() {
            assert!(p.inks.fits(), "{}", p.kind);
            let look = p.inks.look();
            assert_eq!((look.black, look.white), (p.inks.pure[0], p.inks.pure[1]), "{}", p.kind);
            for c in [look.good, look.warn, look.bad, look.busy, look.accent, look.stale] {
                assert!(p.inks.pure.contains(&c), "{}: {c:?} is none of its inks", p.kind);
            }
        }
    }

    #[test]
    fn spectra_packs_as_it_always_did() {
        // two pixels per byte, the left one high, values the E1002's codes
        let idx = image::GrayImage::from_raw(6, 1, vec![0, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!(SPECTRA6.pack(&idx), vec![0x01, 0x23, 0x56]);
        let idx = image::GrayImage::from_raw(8, 1, vec![0, 1, 1, 0, 0, 0, 1, 1]).unwrap();
        assert_eq!(BW.pack(&idx), vec![0b0110_0011]);
    }

    /// A strong colour becomes as many white dots as it is bright, not a plain black or white area.
    #[test]
    fn colours_keep_their_brightness_without_colour() {
        for set in [&BW, &GREY4, &GREY16] {
            for (c, bright) in [([255, 0, 0], 76.0), ([0, 255, 0], 150.0), ([255, 220, 0], 205.0), ([40, 100, 180], 91.0), ([128, 128, 128], 128.0)] {
                let idx = set.quantize(&image::RgbImage::from_pixel(200, 200, image::Rgb(c)), set.measured, true);
                let mean = idx.pixels().map(|p| set.measured[p[0] as usize][0] as f64).sum::<f64>() / idx.len() as f64;
                assert!((mean - bright).abs() < 3.0, "{}: {c:?} came out {mean:.0}, not {bright}", set.key);
            }
        }
    }

    #[test]
    fn four_greys_reach_the_controllers_two_pictures() {
        // black, white, dark, light, twice: codes 0 3 1 2
        let idx = image::GrayImage::from_raw(8, 1, vec![0, 1, 2, 3, 0, 1, 2, 3]).unwrap();
        let frame = GREY4.pack(&idx);
        assert_eq!(frame, vec![0b0011_0110, 0b0011_0110]);
        // as Seeed's library sends them: white 1/1, light 1/0, dark 0/1, black 0/0 (new/old)
        assert_eq!(planes::split(frame[0], frame[1]), (0b0101_0101, 0b0110_0110));

        // whatever pieces the network delivers, the planes come out whole
        let idx = pattern(800, 480, 4);
        let frame = GREY4.pack(&idx);
        for piece in [1, 7, 1024, frame.len()] {
            let (mut s, mut new, mut old) = (planes::Splitter::default(), vec![], vec![]);
            for part in frame.chunks(piece) {
                s.feed(part, &mut new, &mut old);
            }
            assert_eq!((new.len(), old.len()), (48_000, 48_000), "{piece}");
            for (x, y) in [(0, 0), (1, 0), (2, 0), (3, 0), (799, 479), (417, 123)] {
                let (at, bit) = (y as usize * 100 + x as usize / 8, 0x80 >> (x % 8));
                let code = 2 * (new[at] & bit != 0) as u8 + (old[at] & bit != 0) as u8;
                assert_eq!(code, GREY4.codes[idx.get_pixel(x, y)[0] as usize], "{piece}: {x},{y}");
            }
        }
    }

    #[test]
    fn black_and_white_marks_meanings_by_fill() {
        let l = BW.look();
        assert!([l.good, l.warn, l.bad, l.accent, l.stale].iter().all(|c| BW.pure.contains(c)));
        assert!(l.good_fill != l.warn_fill && l.warn_fill != l.bad_fill && l.good_fill != l.bad_fill);
        let s = SPECTRA6.look();
        assert_eq!((s.good, s.warn, s.bad, s.accent), (PURE[5], PURE[2], PURE[3], PURE[4]));
    }
}
