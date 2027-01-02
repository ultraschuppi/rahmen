//! Panels besides the Samsung EM32DX.
//!
//! The Seeed reTerminals E1002 (7.3" Spectra 6) and E1001 (7.5" black and white), both ESP32-S3
//! and 800×480, running the firmware in `firmware/`. Such a panel has no app that decodes a PNG; it gets its picture as the bytes its
//! display controller takes, in the answer to the frame request itself:
//!
//!   GET /api/v1/device/{id}/frame?battery_mv=…&fw=…&bits=…     (token as for every panel)
//!   200  body = the frame, `ETag`, `X-Sleep-Seconds`, `X-Bits` when it is not in the panel's plain format
//!   304  nothing new, the panel keeps its picture and does not refresh
//!   204  nothing to show yet
//!
//! Until it is given pages of its own (`pages.rs`) it follows the household's schedule and shows
//! the slot's photo, without the information column: that is laid out for the large panel.
//!
//! A panel may stand upright or upside down (`Hung`): everything is drawn as seen on the wall
//! and turned into the controller's landscape buffer at the very end.

use anyhow::Result;
use image::GrayImage;
use std::path::Path;

use crate::db::Crop;
use crate::inks::{InkSet, BW, GREY16, GREY4, SPECTRA6};
use crate::render;
use crate::settings::{Display, Tone};

pub struct Small {
    /// `kind` the firmware reports.
    pub kind: &'static str,
    /// How the firmware's device ids start. What a device is follows from its id, which
    /// cannot change, and not from the kind an announcement claims (`device.rs`).
    pub id_prefix: &'static str,
    /// Part of render file names. Append a revision (`e1002b`) when the pipeline changes how a
    /// photo becomes a frame, so files made the old way are not served again.
    pub key: &'static str,
    pub name: &'static str,
    pub w: u32,
    pub h: u32,
    /// Its inks: colours, controller codes, bits per pixel (`inks.rs`).
    pub inks: &'static InkSet,
    /// Runs our firmware (`firmware/`). Without it the panel is a picture address (#42): it
    /// fetches a PNG from `/picture/<secret>.png` and is never announced or paired.
    pub firmware: bool,
    /// Its own buffer stands in portrait (a Kindle): `w` < `h`, and it hangs upright unless set otherwise.
    pub upright: bool,
    /// Tile pages are drawn at `w / scale` × `h / scale` and enlarged, so text on a sharp screen
    /// comes out about as large on the wall as on the 7.3" panel (~128 dpi) they are laid out
    /// for (#49). 1 near that density; must divide `w` and `h`. Photos keep the full size.
    pub scale: u32,
    /// The same panel with more inks for photos, for firmware that says it takes that many bits per
    /// pixel (`bits` in the frame request). Without that word, and for tiles, it is this one.
    pub grey: Option<&'static Small>,
    /// Battery voltage in mV → percent.
    battery: &'static [(f64, f64)],
}

pub const E1002: Small = Small {
    kind: "seeed_e1002",
    id_prefix: "e1002_",
    key: "e1002",
    name: "reTerminal E1002",
    w: 800,
    h: 480,
    inks: &SPECTRA6,
    firmware: true,
    upright: false,
    scale: 1,
    grey: None,
    battery: E100X_BATTERY,
};

/// The same board and battery behind a black and white display. What every firmware for it takes,
/// and all that tiles need; photos go out in four greys where the firmware can show them.
pub const E1001: Small = Small { key: "e1001b", inks: &BW, grey: Some(&E1001_GREY), ..E1001_GREY };

const E1001_GREY: Small = Small {
    kind: "seeed_e1001",
    id_prefix: "e1001_",
    key: "e1001g",
    name: "reTerminal E1001",
    w: 800,
    h: 480,
    inks: &GREY4,
    firmware: true,
    upright: false,
    scale: 1,
    grey: None,
    battery: E100X_BATTERY,
};

/// Seeed names one curve for the whole series; the E1001 and the E1002 have the same 2000 mAh cell.
const E100X_BATTERY: &[(f64, f64)] = &[(3270.0, 0.0), (3410.0, 10.0), (3750.0, 50.0), (3960.0, 90.0), (4150.0, 100.0)];

/// Picture addresses (#42): a panel of this size and these inks, driven by whatever fetches the
/// picture (ESPHome, a script on a Pi, another firmware). More only for devices someone has.
pub const PIC_S6: Small = Small { kind: "picture_spectra6_800x480", id_prefix: "pic_", key: "pic6", name: "Spectra 6 · 800×480", w: 800, h: 480, inks: &SPECTRA6, firmware: false, upright: false, scale: 1, grey: None, battery: &[] };
pub const PIC_BW: Small = Small { kind: "picture_bw_800x480", id_prefix: "pic_", key: "picbwb", name: "1-bit · 800×480", w: 800, h: 480, inks: &BW, firmware: false, upright: false, scale: 1, grey: None, battery: &[] };
pub const PIC_S6_LARGE: Small = Small { kind: "picture_spectra6_1600x1200", id_prefix: "pic_", key: "pic6l", name: "Spectra 6 · 1600×1200", w: 1600, h: 1200, inks: &SPECTRA6, firmware: false, upright: false, scale: 1, grey: None, battery: &[] };

/// Old Kindles behind a picture address (#46): sixteen greys, their buffer in portrait. Untested on
/// hardware. 600×800: Kindle 3/Keyboard, 4, Touch, Basic 7th, 8th and 10th generation.
/// 1072×1448: Paperwhite 3 and 4, Voyage, Oasis 1, Basic 2022 and 2024.
pub const PIC_KINDLE: Small = Small { kind: "picture_kindle_600x800", id_prefix: "pic_", key: "kin", name: "Kindle · 600×800", w: 600, h: 800, inks: &GREY16, firmware: false, upright: true, scale: 1, grey: None, battery: &[] };
pub const PIC_KINDLE_HD: Small = Small { kind: "picture_kindle_1072x1448", id_prefix: "pic_", key: "kinhd", name: "Kindle · 1072×1448", w: 1072, h: 1448, inks: &GREY16, firmware: false, upright: true, scale: 2, grey: None, battery: &[] };

pub const ALL: [&Small; 7] = [&E1002, &E1001, &PIC_S6, &PIC_BW, &PIC_S6_LARGE, &PIC_KINDLE, &PIC_KINDLE_HD];

/// A picture address preset by its kind.
pub fn picture(kind: Option<&str>) -> Option<&'static Small> {
    small(kind).filter(|s| !s.firmware)
}

/// Whether an id or a kind names a picture address: those are made in the web app only.
pub fn is_picture(id: &str, kind: Option<&str>) -> bool {
    ALL.iter().any(|p| !p.firmware && (id.starts_with(p.id_prefix) || kind == Some(p.kind)))
}

/// The small panel a device kind stands for; `None` for the Samsung frame.
pub fn small(kind: Option<&str>) -> Option<&'static Small> {
    ALL.iter().copied().find(|s| Some(s.kind) == kind)
}

/// SQL list of the small panels' kinds, to tell their telemetry from the frame's.
pub fn kinds_sql() -> String {
    ALL.iter().map(|s| format!("'{}'", s.kind)).collect::<Vec<_>>().join(",")
}

/// A small panel the way it hangs. Sizes and pictures are as seen on the wall; `pack` turns
/// them into what the controller takes.
#[derive(Clone)]
pub struct Hung {
    pub panel: &'static Small,
    pub mount: String,
    /// The most bits per pixel its firmware takes.
    bits: u8,
}

impl Hung {
    pub fn new(panel: &'static Small, mount: &str) -> Hung {
        Hung { panel, mount: mount.to_string(), bits: panel.inks.bits }
    }

    /// With what its firmware said it takes; nothing said is the plain format.
    pub fn taking(self, bits: Option<u8>) -> Hung {
        Hung { bits: bits.unwrap_or(self.panel.inks.bits), ..self }
    }

    /// The panel as photos are made for it: with its greys, if its firmware takes them.
    pub fn for_photos(&self) -> Hung {
        match self.panel.grey {
            Some(grey) if self.bits >= grey.inks.bits => Hung::new(grey, &self.mount),
            _ => self.clone(),
        }
    }

    /// As it was built: in landscape, or upright for a panel whose buffer stands (a Kindle).
    pub fn flat(panel: &'static Small) -> Hung {
        Hung::new(panel, panel.natural())
    }

    pub fn portrait(&self) -> bool {
        self.mount.starts_with("portrait")
    }

    /// Width as seen on the wall: the short side in portrait, whichever way the buffer stands.
    pub fn w(&self) -> u32 {
        let (short, long) = (self.panel.w.min(self.panel.h), self.panel.w.max(self.panel.h));
        if self.portrait() { short } else { long }
    }

    pub fn h(&self) -> u32 {
        let (short, long) = (self.panel.w.min(self.panel.h), self.panel.w.max(self.panel.h));
        if self.portrait() { long } else { short }
    }

    /// The turn from the wall to the buffer, named as for a panel built in landscape. An upright
    /// panel (a Kindle) is its own way in `portrait_cw`, upside down in `portrait_ccw`, and turned
    /// a quarter when it lies (`landscape`: its top to the left on the wall, like `portrait_ccw`).
    fn turn(&self) -> &str {
        if !self.panel.upright {
            return &self.mount;
        }
        match self.mount.as_str() {
            "portrait_ccw" => "landscape_flipped",
            "landscape" => "portrait_ccw",
            "landscape_flipped" => "portrait_cw",
            _ => "landscape",
        }
    }

    /// Part of render file names; landscape keeps the plain key it always had.
    pub fn key(&self) -> String {
        if self.mount == "landscape" { self.panel.key.to_string() } else { format!("{}-{}", self.panel.key, self.mount) }
    }

    pub fn pack(&self, idx: &GrayImage) -> Vec<u8> {
        self.panel.pack(&render::to_native(idx, self.turn()))
    }

    pub fn unpack(&self, frame: &[u8]) -> GrayImage {
        render::from_native(&self.panel.unpack(frame), self.turn())
    }

    /// The photo as this panel shows it: the frame's bytes and a preview.
    pub fn render(&self, path: &Path, crop: Option<Crop>, fit: &str, d: &Display, t: &Tone) -> Result<(Vec<u8>, Vec<u8>)> {
        let frame = self.panel.canvas(path, crop, fit, self.w(), self.h(), d, t)?;
        let inks = t.measured_for(self.panel.inks);
        let idx = self.panel.inks.quantize(&frame, inks, t.dither != "none");
        Ok((self.pack(&idx), render::jpeg(&render::simulate(&idx, inks, 900), 85)?))
    }
}

impl Small {
    /// How it hangs when nobody said otherwise.
    pub fn natural(&self) -> &'static str {
        if self.upright { "portrait_cw" } else { "landscape" }
    }

    pub fn battery_pct(&self, mv: f64) -> f64 {
        let c = self.battery;
        if c.is_empty() {
            return 0.0;
        }
        if mv <= c[0].0 {
            return 0.0;
        }
        match c.windows(2).find(|w| mv <= w[1].0) {
            Some(w) => w[0].1 + (mv - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1),
            None => 100.0,
        }
    }

    /// The frame in the panel's own format (`InkSet::pack`).
    pub fn pack(&self, idx: &GrayImage) -> Vec<u8> {
        debug_assert_eq!(idx.dimensions(), (self.w, self.h), "{}", self.kind);
        self.inks.pack(idx)
    }

    /// The inverse of `pack`: ink indices from a frame, for previews.
    pub fn unpack(&self, frame: &[u8]) -> GrayImage {
        self.inks.unpack(frame, self.w, self.h)
    }

    /// The photo laid into `w` × `h` with the tone applied, before quantizing.
    /// `crop` is the photo's cutout for the way the panel hangs; it is narrowed to the wanted shape around its centre.
    #[allow(clippy::too_many_arguments)]
    pub fn canvas(&self, path: &Path, crop: Option<Crop>, fit: &str, w: u32, h: u32, d: &Display, t: &Tone) -> Result<image::RgbImage> {
        let img = render::open_photo(path)?;
        let fit = match fit {
            "crop" | "whole" => fit,
            _ if crop.is_some() || render::crop_loss(img.width(), img.height(), w, h) <= d.auto_crop_limit => "crop",
            _ => "whole",
        };
        let bg = if d.background == "black" { [0, 0, 0] } else { [255, 255, 255] };
        let mut frame = render::compose(&img, w, h, fit, crop, bg);
        render::apply_tone(&mut frame, t);
        // greys keep the full range: one or two bits live from contrast
        if !self.inks.grey {
            render::into_ink_range(&mut frame, t.measured_for(self.inks));
        }
        Ok(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn frame_has_the_panels_size_and_codes() {
        let mut idx = GrayImage::from_pixel(800, 480, Luma([1]));
        idx.put_pixel(0, 0, Luma([4]));
        idx.put_pixel(1, 0, Luma([5]));
        let raw = E1002.pack(&idx);
        assert_eq!(raw.len(), 800 * 480 / 2);
        // blue and green are 5 and 6 on the controller; white stays 1
        assert_eq!((raw[0], raw[1]), (0x56, 0x11));
        assert_eq!(E1002.unpack(&raw), idx);
    }

    /// What the E1001's driver sends on as it is: 48 000 bytes, the leftmost pixel in the
    /// highest bit, a set bit is white.
    #[test]
    fn a_black_and_white_frame_is_one_bit_per_pixel() {
        let mut idx = GrayImage::from_pixel(800, 480, Luma([1]));
        idx.put_pixel(0, 0, Luma([0]));
        idx.put_pixel(9, 0, Luma([0]));
        let raw = E1001.pack(&idx);
        assert_eq!(raw.len(), 48_000);
        assert_eq!((raw[0], raw[1], raw[2]), (0b0111_1111, 0b1011_1111, 0xFF));
        for mount in crate::settings::MOUNTS {
            let hung = Hung::new(&E1001, mount);
            let mut idx = GrayImage::from_pixel(hung.w(), hung.h(), Luma([1]));
            idx.put_pixel(3, 0, Luma([0]));
            assert_eq!(hung.unpack(&hung.pack(&idx)), idx, "{mount}");
        }
    }

    /// Four greys only for photos, and only where the firmware asked for them.
    #[test]
    fn greys_are_for_firmware_that_takes_them() {
        for (bits, key, len) in [(None, "e1001b", 48_000), (Some(1), "e1001b", 48_000), (Some(2), "e1001g", 96_000)] {
            let hung = Hung::flat(&E1001).taking(bits);
            assert_eq!(hung.panel.inks.bits, 1);
            let photos = hung.for_photos();
            assert_eq!((photos.key().as_str(), photos.pack(&GrayImage::from_pixel(800, 480, Luma([1]))).len()), (key, len), "{bits:?}");
        }
        assert_eq!(Hung::flat(&E1002).taking(Some(2)).for_photos().key(), "e1002");
        assert_eq!(small(Some("seeed_e1001")).unwrap().key, "e1001b");
    }

    #[test]
    fn a_turned_panel_is_drawn_upright_and_sent_lying() {
        for mount in crate::settings::MOUNTS {
            let hung = Hung::new(&E1002, mount);
            let (w, h) = if mount.starts_with("portrait") { (480, 800) } else { (800, 480) };
            assert_eq!((hung.w(), hung.h()), (w, h), "{mount}");
            let mut idx = GrayImage::from_pixel(w, h, Luma([1]));
            idx.put_pixel(3, 0, Luma([4]));
            let raw = hung.pack(&idx);
            assert_eq!(raw.len(), 800 * 480 / 2, "{mount}");
            assert_eq!(hung.unpack(&raw), idx, "{mount}");
        }
        // only in landscape is the top left corner on the wall where the controller starts
        let mut idx = GrayImage::from_pixel(480, 800, Luma([1]));
        idx.put_pixel(0, 0, Luma([0]));
        assert_eq!(Hung::new(&E1002, "portrait_ccw").pack(&idx)[399], 0x10);
        assert_eq!(Hung::new(&E1002, "portrait_cw").pack(&idx)[479 * 400], 0x01);
        assert_eq!((Hung::flat(&E1002).key(), Hung::new(&E1002, "portrait_cw").key()), ("e1002".to_string(), "e1002-portrait_cw".to_string()));
    }

    #[test]
    fn battery_follows_the_curve() {
        assert_eq!(E1002.battery_pct(4200.0), 100.0);
        assert_eq!(E1002.battery_pct(3750.0), 50.0);
        assert_eq!(E1002.battery_pct(3000.0), 0.0);
        assert!((E1002.battery_pct(3855.0) - 70.0).abs() < 0.01);
    }

    /// Names are shown in the web app: no text that went through a wrong encoding (Ã, Â, â).
    #[test]
    fn preset_names_are_clean_text() {
        for p in ALL {
            assert!(!p.name.contains(['\u{c3}', '\u{c2}', '\u{e2}']), "{}", p.name);
        }
        assert_eq!(PIC_KINDLE.name, "Kindle · 600×800");
    }

    #[test]
    fn only_known_kinds_are_small() {
        assert!(small(Some("seeed_e1002")).is_some() && small(Some("seeed_e1001")).is_some());
        assert!(small(Some("samsung_em32dx")).is_none() && small(None).is_none());
    }
}
