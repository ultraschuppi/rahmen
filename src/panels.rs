//! Panels besides the Samsung EM32DX.
//!
//! So far one: the Seeed reTerminal E1002 (ESP32-S3, 7.3" Spectra 6, 800×480) running the tafel
//! firmware. Such a panel has no app that decodes a PNG; it gets its picture as the bytes its
//! display controller takes, in the answer to the frame request itself:
//!
//!   GET /api/v1/device/{id}/frame?battery_mv=…&fw=…     (token as for every panel)
//!   200  body = the frame, `ETag`, `X-Sleep-Seconds`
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
use crate::inks::{InkSet, BW, SPECTRA6};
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
    battery: &[(3270.0, 0.0), (3410.0, 10.0), (3750.0, 50.0), (3960.0, 90.0), (4150.0, 100.0)],
};

/// Picture addresses (#42): a panel of this size and these inks, driven by whatever fetches the
/// picture (ESPHome, a script on a Pi, another firmware). More only for devices someone has.
pub const PIC_S6: Small = Small { kind: "picture_spectra6_800x480", id_prefix: "pic_", key: "pic6", name: "Spectra 6 · 800×480", w: 800, h: 480, inks: &SPECTRA6, firmware: false, battery: &[] };
pub const PIC_BW: Small = Small { kind: "picture_bw_800x480", id_prefix: "pic_", key: "picbw", name: "1-bit · 800×480", w: 800, h: 480, inks: &BW, firmware: false, battery: &[] };
pub const PIC_S6_LARGE: Small = Small { kind: "picture_spectra6_1600x1200", id_prefix: "pic_", key: "pic6l", name: "Spectra 6 · 1600×1200", w: 1600, h: 1200, inks: &SPECTRA6, firmware: false, battery: &[] };

pub const ALL: [&Small; 4] = [&E1002, &PIC_S6, &PIC_BW, &PIC_S6_LARGE];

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
}

impl Hung {
    pub fn new(panel: &'static Small, mount: &str) -> Hung {
        Hung { panel, mount: mount.to_string() }
    }

    /// As it was built: in landscape.
    pub fn flat(panel: &'static Small) -> Hung {
        Hung::new(panel, "landscape")
    }

    pub fn portrait(&self) -> bool {
        self.mount.starts_with("portrait")
    }

    pub fn w(&self) -> u32 {
        if self.portrait() { self.panel.h } else { self.panel.w }
    }

    pub fn h(&self) -> u32 {
        if self.portrait() { self.panel.w } else { self.panel.h }
    }

    /// Part of render file names; landscape keeps the plain key it always had.
    pub fn key(&self) -> String {
        if self.mount == "landscape" { self.panel.key.to_string() } else { format!("{}-{}", self.panel.key, self.mount) }
    }

    pub fn pack(&self, idx: &GrayImage) -> Vec<u8> {
        self.panel.pack(&render::to_native(idx, &self.mount))
    }

    pub fn unpack(&self, frame: &[u8]) -> GrayImage {
        render::from_native(&self.panel.unpack(frame), &self.mount)
    }

    /// The photo as this panel shows it: the frame's bytes and a preview.
    pub fn render(&self, path: &Path, crop: Option<Crop>, fit: &str, d: &Display, t: &Tone) -> Result<(Vec<u8>, Vec<u8>)> {
        let frame = self.panel.canvas(path, crop, fit, self.w(), self.h(), d, t)?;
        let inks = t.measured_for(self.panel.inks);
        let idx = render::quantize(&frame, inks, t.dither != "none");
        Ok((self.pack(&idx), render::jpeg(&render::simulate(&idx, inks, 900), 85)?))
    }
}

impl Small {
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

    #[test]
    fn only_known_kinds_are_small() {
        assert!(small(Some("seeed_e1002")).is_some());
        assert!(small(Some("samsung_em32dx")).is_none() && small(None).is_none());
    }
}
