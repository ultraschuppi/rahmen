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

use anyhow::Result;
use image::GrayImage;
use std::path::Path;

use crate::db::Crop;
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
    /// What the display controller calls our inks 0..5 (black, white, yellow, red, blue, green).
    codes: [u8; 6],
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
    codes: [0, 1, 2, 3, 5, 6],
    battery: &[(3270.0, 0.0), (3410.0, 10.0), (3750.0, 50.0), (3960.0, 90.0), (4150.0, 100.0)],
};

pub const ALL: [&Small; 1] = [&E1002];

/// The small panel a device kind stands for; `None` for the Samsung frame.
pub fn small(kind: Option<&str>) -> Option<&'static Small> {
    ALL.iter().copied().find(|s| Some(s.kind) == kind)
}

/// SQL list of the small panels' kinds, to tell their telemetry from the frame's.
pub fn kinds_sql() -> String {
    ALL.iter().map(|s| format!("'{}'", s.kind)).collect::<Vec<_>>().join(",")
}

impl Small {
    pub fn battery_pct(&self, mv: f64) -> f64 {
        let c = self.battery;
        if mv <= c[0].0 {
            return 0.0;
        }
        match c.windows(2).find(|w| mv <= w[1].0) {
            Some(w) => w[0].1 + (mv - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1),
            None => 100.0,
        }
    }

    /// Two pixels per byte, the left one in the high half.
    pub fn pack(&self, idx: &GrayImage) -> Vec<u8> {
        let code = |x: u32, y: u32| self.codes[idx.get_pixel(x, y)[0].min(5) as usize];
        let mut out = Vec::with_capacity((self.w * self.h / 2) as usize);
        for y in 0..self.h {
            for x in (0..self.w).step_by(2) {
                out.push(code(x, y) << 4 | code(x + 1, y));
            }
        }
        out
    }

    /// The inverse of `pack`: ink indices from a frame, for previews.
    pub fn unpack(&self, frame: &[u8]) -> GrayImage {
        let ink = |code: u8| self.codes.iter().position(|c| *c == code).unwrap_or(1) as u8;
        GrayImage::from_fn(self.w, self.h, |x, y| {
            let b = frame.get((y * self.w / 2 + x / 2) as usize).copied().unwrap_or(0x11);
            image::Luma([ink(if x % 2 == 0 { b >> 4 } else { b & 15 })])
        })
    }

    /// The photo laid into `w` × `h` with the tone applied, before quantizing.
    /// `crop` is the photo's landscape cutout; it is narrowed to the wanted shape around its centre.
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

    /// The photo as this panel shows it: the frame's bytes and a preview.
    pub fn render(&self, path: &Path, crop: Option<Crop>, fit: &str, d: &Display, t: &Tone) -> Result<(Vec<u8>, Vec<u8>)> {
        let frame = self.canvas(path, crop, fit, self.w, self.h, d, t)?;
        let idx = render::quantize(&frame, &t.measured, t.dither != "none");
        Ok((self.pack(&idx), render::jpeg(&render::simulate(&idx, &t.measured, 900), 85)?))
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
