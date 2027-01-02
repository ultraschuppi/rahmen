//! Turn a photo into a frame for the panel.
//!
//! open (EXIF-upright) → crop or fit to the logical size → tone for the dark Spectra 6 inks
//! → Floyd–Steinberg dither against the MEASURED ink colours → indices 0..5
//! → rotate into the panel's native 2560×1440 buffer → 4-bit indexed PNG with the PURE colours.
//! The panel app paints that PNG pixel for pixel.

use anyhow::{Context, Result};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, ImageDecoder, ImageReader, Luma, Rgb, RgbImage};
use std::io::Cursor;
use std::path::Path;

use crate::db::Crop;
use crate::settings::{Display, Tone, PURE};

pub const NATIVE_W: u32 = 2560;
pub const NATIVE_H: u32 = 1440;

/// The largest picture taken in (a 48-megapixel phone photo is 8064 px wide) and the memory
/// its decoding may take: a Pi 3 has 1 GB, and a small file can claim to be huge (a 16-bit
/// PNG of 8k × 8k is half a gigabyte).
pub const MAX_SIDE: u32 = 10_000;
pub const MAX_ALLOC: u64 = 160 * 1024 * 1024;

pub fn limits() -> image::Limits {
    let mut l = image::Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(MAX_ALLOC);
    l
}

/// Opens a photo upright (EXIF orientation applied), flattened onto white.
pub fn open_photo(path: &Path) -> Result<RgbImage> {
    open_photo_within(path, None)
}

/// As `open_photo`, refusing pictures beyond `limits` before decoding them. Every new picture
/// is opened this way once (`library::add_bytes`); what is stored passed it, so rendering
/// the library later needs no limit (and older, larger pictures keep working).
pub fn open_photo_within(path: &Path, limits: Option<image::Limits>) -> Result<RgbImage> {
    let mut dec = ImageReader::open(path)?.with_guessed_format()?.into_decoder().context("unknown image format")?;
    if let Some(l) = limits {
        let (w, h) = dec.dimensions();
        if w.max(h) > l.max_image_width.unwrap_or(u32::MAX).min(l.max_image_height.unwrap_or(u32::MAX)) {
            return Err(TooLarge(tr!("the picture is too large ({w}×{h})", "das Bild ist zu groß ({w}×{h})")).into());
        }
        let too_much = || TooLarge(tr!("the picture needs too much memory to open ({w}×{h})", "das Bild braucht zum Öffnen zu viel Speicher ({w}×{h})"));
        dec.set_limits(l).map_err(|_| too_much())?;
        if dec.total_bytes() > MAX_ALLOC {
            return Err(too_much().into());
        }
    }
    let orientation = dec.orientation().ok();
    let mut img = DynamicImage::from_decoder(dec)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok(match img {
        DynamicImage::ImageRgb8(i) => i,
        other if other.color().has_alpha() => {
            let rgba = other.to_rgba8();
            let mut out = RgbImage::new(rgba.width(), rgba.height());
            for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
                let a = p[3] as u32;
                for c in 0..3 {
                    o[c] = ((p[c] as u32 * a + 255 * (255 - a)) / 255) as u8;
                }
            }
            out
        }
        other => other.to_rgb8(),
    })
}

/// A picture beyond `limits`: refused, or for a JPEG from the household opened smaller
/// (`open_large_jpeg`).
#[derive(Debug)]
pub struct TooLarge(pub String);

impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TooLarge {}

/// Opens a JPEG too large to open whole at the largest eighth (1/2, 1/4, 1/8: the scaling
/// happens in the IDCT, so the full-size picture is never in memory) whose result stays within
/// `MAX_SIDE` and `MAX_ALLOC`; upright, as `open_photo`. Returns the picture and its full size.
///
/// Only DCT JPEGs scale: a lossless one (SOF3) is decoded at full size whatever is asked, so it
/// is refused. A progressive one keeps every coefficient while it decodes; that is bounded from
/// the frame the decoder itself read, every component counted at full resolution.
pub fn open_large_jpeg(bytes: &[u8]) -> Result<(RgbImage, (u32, u32))> {
    use jpeg_decoder::{CodingProcess, PixelFormat};
    let unreadable = |e: &dyn std::fmt::Display| anyhow::anyhow!(tr!("JPEG cannot be read: {e}", "JPEG nicht lesbar: {e}"));
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    dec.read_info().map_err(|e| unreadable(&e))?;
    let info = dec.info().ok_or_else(|| unreadable(&"no frame"))?;
    let (w, h) = (info.width as u32, info.height as u32);
    let comps: u64 = match info.pixel_format {
        PixelFormat::RGB24 => 3,
        PixelFormat::L8 => 1,
        _ => return Err(TooLarge(tr!("the picture is too large ({w}×{h}) and in a colour format that cannot be scaled down", "das Bild ist zu groß ({w}×{h}) und in einem Farbformat, das sich nicht verkleinern lässt")).into()),
    };
    let coefficients = match info.coding_process {
        CodingProcess::DctSequential => 0,
        CodingProcess::DctProgressive => progressive_bound(w, h, comps),
        CodingProcess::Lossless => {
            return Err(TooLarge(tr!("the picture is too large ({w}×{h}) and saved as lossless JPEG, which cannot be opened smaller", "das Bild ist zu groß ({w}×{h}) und als verlustfreies JPEG gespeichert, das sich nicht kleiner öffnen lässt")).into())
        }
    };
    if coefficients > MAX_ALLOC / 2 {
        return Err(TooLarge(tr!(
            "the picture is too large ({w}×{h}) and saved as progressive JPEG, which cannot be opened smaller; save it as a normal (baseline) JPEG",
            "das Bild ist zu groß ({w}×{h}) und als progressives JPEG gespeichert, das sich nicht kleiner öffnen lässt; als normales (Baseline-)JPEG speichern"
        ))
        .into());
    }
    // the largest eighth whose result fits: 6 bytes a pixel covers the decoded buffer, its RGB
    // form and the upright copy a rotation makes, for grey as for colour
    let scaled = |len: u32, s: u32| (len * s - 1) / 8 + 1;
    let Some(s) = [8u32, 4, 2, 1].into_iter().find(|&s| {
        let (sw, sh) = (scaled(w, s), scaled(h, s));
        sw.max(sh) <= MAX_SIDE && sw as u64 * sh as u64 * 6 + coefficients <= MAX_ALLOC
    }) else {
        return Err(TooLarge(tr!("the picture is too large ({w}×{h})", "das Bild ist zu groß ({w}×{h})")).into());
    };
    // the orientation before decoding, from the EXIF segment alone
    let orientation = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()
        .and_then(|x| x.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)))
        .and_then(|o| image::metadata::Orientation::from_exif(o as u8));
    let (sw, sh) = (scaled(w, s), scaled(h, s));
    dec.scale(sw as u16, sh as u16).map_err(|e| unreadable(&e))?;
    dec.set_max_decoding_buffer_size(MAX_ALLOC as usize);
    let px = dec.decode().map_err(|e| unreadable(&e))?;
    let info = dec.info().ok_or_else(|| unreadable(&"no frame"))?;
    let (ow, oh) = (info.width as u32, info.height as u32);
    if ow.max(oh) > MAX_SIDE {
        return Err(TooLarge(tr!("the picture is too large ({w}×{h})", "das Bild ist zu groß ({w}×{h})")).into());
    }
    let img = match info.pixel_format {
        PixelFormat::RGB24 => RgbImage::from_raw(ow, oh, px),
        _ => GrayImage::from_raw(ow, oh, px).map(|g| DynamicImage::ImageLuma8(g).to_rgb8()),
    }
    .ok_or_else(|| unreadable(&"pixel data"))?;
    let mut img = DynamicImage::ImageRgb8(img);
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    let img = match img {
        DynamicImage::ImageRgb8(i) => i,
        other => other.to_rgb8(),
    };
    Ok((img, (w, h)))
}

/// What a progressive JPEG's coefficients may take while it decodes: 2 bytes each, every
/// component at full resolution, padded to whole MCUs of the largest sampling (4 × 8 px).
fn progressive_bound(w: u32, h: u32, comps: u64) -> u64 {
    comps * (w as u64).div_ceil(32) * 4 * ((h as u64).div_ceil(32) * 4) * 64 * 2
}

/// Share of the photo lost when it is cropped to fill tw × th.
pub fn crop_loss(w: u32, h: u32, tw: u32, th: u32) -> f32 {
    let a = w as f32 / h as f32;
    let t = tw as f32 / th as f32;
    1.0 - if a > t { t / a } else { a / t }
}

/// The largest centred rectangle of aspect tw:th, as a crop.
pub fn centre_crop(w: u32, h: u32, tw: u32, th: u32) -> Crop {
    let a = w as f32 / h as f32;
    let t = tw as f32 / th as f32;
    if a > t {
        let cw = t / a;
        Crop { x: (1.0 - cw) / 2.0, y: 0.0, w: cw, h: 1.0 }
    } else {
        let ch = a / t;
        Crop { x: 0.0, y: (1.0 - ch) / 2.0, w: 1.0, h: ch }
    }
}

/// Which way a photo is shown: "crop" (fills the frame) or "whole" (with a margin).
pub fn effective_fit(fit: &str, crop: Option<Crop>, w: u32, h: u32, d: &Display) -> &'static str {
    let (tw, th) = d.logical_size();
    match fit {
        "crop" => "crop",
        "whole" => "whole",
        _ if crop.is_some() => "crop",
        _ if crop_loss(w, h, tw, th) <= d.auto_crop_limit => "crop",
        _ => "whole",
    }
}

fn resize(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    // A cheap first step for big photos keeps a Pi 2 at a few seconds per frame.
    if img.width() > w * 3 && img.height() > h * 3 {
        let mid = imageops::resize(img, w * 2, h * 2, FilterType::Triangle);
        return imageops::resize(&mid, w, h, FilterType::Lanczos3);
    }
    imageops::resize(img, w, h, FilterType::Lanczos3)
}

pub fn compose(img: &RgbImage, tw: u32, th: u32, fit: &str, crop: Option<Crop>, background: [u8; 3]) -> RgbImage {
    let (w, h) = img.dimensions();
    if fit == "crop" {
        let c = fix_aspect(crop.unwrap_or_else(|| centre_crop(w, h, tw, th)), w, h, tw, th);
        let x = (c.x * w as f32).round() as u32;
        let y = (c.y * h as f32).round() as u32;
        let cw = ((c.w * w as f32).round() as u32).clamp(1, w - x.min(w - 1));
        let ch = ((c.h * h as f32).round() as u32).clamp(1, h - y.min(h - 1));
        let part = imageops::crop_imm(img, x.min(w - 1), y.min(h - 1), cw, ch).to_image();
        return resize(&part, tw, th);
    }
    let s = f32::min(tw as f32 / w as f32, th as f32 / h as f32);
    let sw = ((w as f32 * s).round() as u32).clamp(1, tw);
    let sh = ((h as f32 * s).round() as u32).clamp(1, th);
    let mut canvas = RgbImage::from_pixel(tw, th, Rgb(background));
    imageops::replace(&mut canvas, &resize(img, sw, sh), ((tw - sw) / 2) as i64, ((th - sh) / 2) as i64);
    canvas
}

/// Clamp a crop into the photo and give it exactly the frame's aspect, around its centre.
pub fn fix_aspect(c: Crop, w: u32, h: u32, tw: u32, th: u32) -> Crop {
    let t = (tw as f32 / th as f32) / (w as f32 / h as f32); // wanted c.w / c.h in shares
    let (mut cw, mut ch) = (c.w.clamp(0.02, 1.0), c.h.clamp(0.02, 1.0));
    if cw / ch > t { cw = ch * t } else { ch = cw / t }
    if cw > 1.0 { ch /= cw; cw = 1.0 }
    if ch > 1.0 { cw /= ch; ch = 1.0 }
    let cx = c.x + c.w / 2.0;
    let cy = c.y + c.h / 2.0;
    Crop {
        x: (cx - cw / 2.0).clamp(0.0, 1.0 - cw),
        y: (cy - ch / 2.0).clamp(0.0, 1.0 - ch),
        w: cw,
        h: ch,
    }
}

fn luma(p: &Rgb<u8>) -> f32 {
    0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32
}

/// 0 below `a`, 1 above `b`, smooth between.
fn ramp(v: f32, a: f32, b: f32) -> f32 {
    let x = ((v - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// How colourful a pixel is, 0 (grey) to 1.
fn colourfulness(r: f32, g: f32, b: f32) -> f32 {
    let hi = r.max(g).max(b);
    (hi - r.min(g).min(b)) / hi.max(1.0)
}

/// The factor per channel that takes `strength` of a photo's colour cast out (lamp light on a
/// white table). The cast is read from the nearly grey pixels only, so an orange cat or a blue
/// sky does not count as one; dark and blown-out pixels (and a white border) say nothing, and a
/// photo with hardly any grey is left alone.
fn balance(img: &RgbImage, strength: f32) -> [f32; 3] {
    let (mut sum, mut weight, mut n) = ([0f64; 3], 0f64, 0f64);
    // every 7th pixel tells as much as all of them
    for p in img.pixels().step_by(7) {
        // the border around a whole photo is no part of it
        if p.0 == [0; 3] || p.0 == [255; 3] {
            continue;
        }
        let c = p.0.map(|v| v as f32);
        let w = (1.0 - ramp(colourfulness(c[0], c[1], c[2]), 0.12, 0.35)) * ramp(luma(p), 40.0, 90.0) * (1.0 - ramp(c[0].max(c[1]).max(c[2]), 235.0, 252.0));
        for i in 0..3 {
            sum[i] += (w * c[i]) as f64;
        }
        weight += w as f64;
        n += 1.0;
    }
    if weight <= 0.0 {
        return [1.0; 3];
    }
    let m = sum.map(|s| (s / weight) as f32);
    let grey = 0.299 * m[0] + 0.587 * m[1] + 0.114 * m[2];
    let s = strength.clamp(0.0, 1.0) * ramp((weight / n) as f32, 0.03, 0.15);
    m.map(|c| 1.0 + s * ((grey / c.max(1.0)).clamp(0.85, 1.18) - 1.0))
}

pub fn apply_tone(img: &mut RgbImage, t: &Tone) {
    let gain = balance(img, t.white_balance);
    if gain != [1.0; 3] {
        for p in img.pixels_mut() {
            // white stays white: the border, and light that is blown out
            let k = 1.0 - ramp(p[0].min(p[1]).min(p[2]) as f32, 240.0, 255.0);
            for c in 0..3 {
                p[c] = (p[c] as f32 * (1.0 + k * (gain[c] - 1.0))).round().min(255.0) as u8;
            }
        }
    }
    // One lookup table per channel for the point operations, built from the image's statistics.
    let n = (img.width() * img.height()) as f32;
    let mut hist = [0u32; 256];
    let mut sum = 0f64;
    for p in img.pixels() {
        let l = luma(p);
        hist[l.round().clamp(0.0, 255.0) as usize] += 1;
        sum += l as f64;
    }
    let (mut lo, mut hi) = (0f32, 255f32);
    if t.autocontrast {
        let cut = n * 0.005;
        let mut acc = 0.0;
        for (i, c) in hist.iter().enumerate() {
            acc += *c as f32;
            if acc > cut {
                lo = i as f32;
                break;
            }
        }
        acc = 0.0;
        for (i, c) in hist.iter().enumerate().rev() {
            acc += *c as f32;
            if acc > cut {
                hi = i as f32;
                break;
            }
        }
        if hi - lo < 16.0 {
            lo = 0.0;
            hi = 255.0;
        }
    }
    // Contrast pivots around the mean grey after autocontrast and exposure (as Pillow does).
    let mean = ((sum as f32 / n) - lo) * 255.0 / (hi - lo) * t.exposure;
    let s = t.scurve.clamp(0.0, 1.0);
    let lut: Vec<f32> = (0..256)
        .map(|i| {
            let mut v = (i as f32 - lo) * 255.0 / (hi - lo);
            v *= t.exposure;
            v = mean + t.contrast * (v - mean);
            v.clamp(0.0, 255.0)
        })
        .collect();
    let curve = |v: f32| -> f32 {
        let x = (v / 255.0).clamp(0.0, 1.0);
        255.0 * ((1.0 - s) * x + s * x * x * (3.0 - 2.0 * x))
    };
    for p in img.pixels_mut() {
        let r = lut[p[0] as usize];
        let g = lut[p[1] as usize];
        let b = lut[p[2] as usize];
        let l = 0.299 * r + 0.587 * g + 0.114 * b;
        // more saturation is for what has a colour: on a nearly grey table it only shows a tint
        let k = if t.saturation > 1.0 {
            1.0 + (t.saturation - 1.0) * ramp(colourfulness(p[0] as f32, p[1] as f32, p[2] as f32), 0.08, 0.40)
        } else {
            t.saturation
        };
        let sat = |c: f32| curve((l + k * (c - l)).clamp(0.0, 255.0)).round() as u8;
        *p = Rgb([sat(r), sat(g), sat(b)]);
    }
    if t.sharpen > 0.0 {
        let blurred = imageops::fast_blur(img, 2.0);
        let amount = 1.5 * t.sharpen;
        for (p, b) in img.pixels_mut().zip(blurred.pixels()) {
            for c in 0..3 {
                let d = p[c] as f32 - b[c] as f32;
                if d.abs() >= 3.0 {
                    p[c] = (p[c] as f32 + amount * d).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

fn nearest(pal: &[[f32; 3]], r: f32, g: f32, b: f32) -> usize {
    let mut best = 0;
    let mut bd = f32::MAX;
    for (i, c) in pal.iter().enumerate() {
        // weighted RGB distance: closer to how the eye judges it than plain RGB
        let (dr, dg, db) = (r - c[0], g - c[1], b - c[2]);
        let d = 0.30 * dr * dr + 0.59 * dg * dg + 0.11 * db * db;
        if d < bd {
            bd = d;
            best = i;
        }
    }
    best
}

/// Lays a photo's tones into what colour inks can show: black becomes the black ink, white the
/// white one, the rest evenly between. Paper white is no brighter than a light grey on a screen;
/// without this everything above it (sky, sand, a white shirt) came out as one empty area.
pub fn into_ink_range(img: &mut RgbImage, measured: &[[u8; 3]]) {
    let (black, white) = (measured[0], measured[1]);
    let lut: [[u8; 256]; 3] = std::array::from_fn(|c| {
        let (lo, hi) = (black[c] as f32, white[c] as f32);
        std::array::from_fn(|v| (lo + v as f32 * (hi - lo) / 255.0).round() as u8)
    });
    for p in img.pixels_mut() {
        for c in 0..3 {
            p[c] = lut[c][p[c] as usize];
        }
    }
}

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn along(a: V3, d: V3, t: f32) -> V3 {
    [a[0] + t * d[0], a[1] + t * d[1], a[2] + t * d[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The colours a set of inks can mix by dithering: the solid between the measured inks. A colour
/// outside it (a bright sky blue) has no mix; dithered as it is, its error piles up in one channel
/// until it is cut off and the area turns white. `printable` gives the closest mix instead, where
/// a difference in brightness counts less than one in colour.
struct Gamut {
    /// Faces as plane (outward normal, offset) and corners, in the space of `to_space`.
    faces: Vec<(V3, f32, [V3; 3])>,
    /// `closest` at every `STEP`th value of each channel; colours outside are read between them.
    grid: Vec<V3>,
}

impl Gamut {
    const STEP: usize = 15;
    const N: usize = 255 / Self::STEP + 1;
    /// How much brightness counts against colour.
    const BRIGHTNESS: f32 = 0.7;

    /// Brightness and two colour differences, as in YCbCr.
    fn to_space(c: V3) -> V3 {
        let y = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        [y * Self::BRIGHTNESS, (c[2] - y) * 0.564, (c[0] - y) * 0.713]
    }

    fn from_space(s: V3) -> V3 {
        let y = s[0] / Self::BRIGHTNESS;
        let (b, r) = (y + s[1] / 0.564, y + s[2] / 0.713);
        [r, (y - 0.299 * r - 0.114 * b) / 0.587, b]
    }

    /// None when the inks span no solid (fewer than four, or all in one plane).
    fn new(measured: &[[u8; 3]]) -> Option<Gamut> {
        let p: Vec<V3> = measured.iter().map(|c| Self::to_space(c.map(|v| v as f32))).collect();
        let mut faces = Vec::new();
        let mut solid = false;
        for i in 0..p.len() {
            for j in i + 1..p.len() {
                for k in j + 1..p.len() {
                    let n = cross(sub(p[j], p[i]), sub(p[k], p[i]));
                    let len = dot(n, n).sqrt();
                    if len < 1e-3 {
                        continue;
                    }
                    let n = n.map(|v| v / len);
                    let side: Vec<f32> = p.iter().map(|q| dot(n, sub(*q, p[i]))).collect();
                    let (above, below) = (side.iter().any(|d| *d > 0.01), side.iter().any(|d| *d < -0.01));
                    solid |= above || below;
                    if above && below {
                        continue;
                    }
                    let n = if above { n.map(|v| -v) } else { n };
                    faces.push((n, dot(n, p[i]), [p[i], p[j], p[k]]));
                }
            }
        }
        if !solid {
            return None;
        }
        let mut g = Gamut { faces, grid: Vec::with_capacity(Self::N.pow(3)) };
        for i in 0..Self::N.pow(3) {
            let c = [i / (Self::N * Self::N), i / Self::N % Self::N, i % Self::N].map(|v| (v * Self::STEP) as f32);
            g.grid.push(g.closest(c));
        }
        Some(g)
    }

    fn holds(&self, s: V3) -> bool {
        self.faces.iter().all(|(n, d, _)| dot(*n, s) <= d + 0.3)
    }

    /// The closest colour inside, exactly.
    fn closest(&self, c: V3) -> V3 {
        let s = Self::to_space(c);
        if self.holds(s) {
            return c;
        }
        let mut best = (f32::MAX, s);
        let mut offer = |q: V3| {
            let d = sub(s, q);
            if dot(d, d) < best.0 {
                best = (dot(d, d), q);
            }
        };
        for (n, d, t) in &self.faces {
            let q = along(s, *n, d - dot(*n, s));
            let sides = [0, 1, 2].map(|i| dot(cross(sub(t[(i + 1) % 3], t[i]), sub(q, t[i])), *n));
            if sides.iter().all(|v| *v >= 0.0) || sides.iter().all(|v| *v <= 0.0) {
                offer(q);
            }
            for i in 0..3 {
                let e = sub(t[(i + 1) % 3], t[i]);
                offer(along(t[i], e, (dot(sub(s, t[i]), e) / dot(e, e)).clamp(0.0, 1.0)));
            }
        }
        Self::from_space(best.1)
    }

    /// What is printed for a colour: itself when the inks can mix it.
    fn printable(&self, c: V3) -> V3 {
        if self.holds(Self::to_space(c)) {
            return c;
        }
        // the solid comes to a point at white and at black: the grid would cut it off and put
        // dots on snow and on clean paper
        if c.iter().all(|v| *v > 205.0) || c.iter().all(|v| *v < 50.0) {
            return self.closest(c);
        }
        let at = c.map(|v| ((v / Self::STEP as f32) as usize).min(Self::N - 2));
        let f: V3 = std::array::from_fn(|i| c[i] / Self::STEP as f32 - at[i] as f32);
        let mut out = [0f32; 3];
        for corner in 0..8 {
            let bit = [corner >> 2 & 1, corner >> 1 & 1, corner & 1];
            let w: f32 = (0..3).map(|i| if bit[i] == 1 { f[i] } else { 1.0 - f[i] }).product();
            let g = self.grid[((at[0] + bit[0]) * Self::N + at[1] + bit[1]) * Self::N + at[2] + bit[2]];
            out = along(out, g, w);
        }
        out
    }
}

/// RGB → ink indices (0..palette length), dithered against the measured ink colours. Colours the
/// inks cannot mix are first taken to the closest they can.
pub fn quantize(img: &RgbImage, measured: &[[u8; 3]], dither: bool) -> GrayImage {
    let (w, h) = img.dimensions();
    let pal: Vec<[f32; 3]> = measured.iter().map(|c| c.map(|v| v as f32)).collect();
    let mut out = GrayImage::new(w, h);
    let wu = w as usize;
    let mut cur = vec![[0f32; 3]; wu + 2];
    let mut next = vec![[0f32; 3]; wu + 2];
    let gamut = if dither { Gamut::new(measured) } else { None };
    // neighbours are often the same colour (tiles, a border)
    let mut last = (Rgb([0u8; 3]), None);
    for y in 0..h {
        for x in 0..w {
            let px = *img.get_pixel(x, y);
            let p = match last {
                (l, Some(p)) if l == px => p,
                _ => {
                    let c = px.0.map(|v| v as f32);
                    gamut.as_ref().map_or(c, |g| g.printable(c))
                }
            };
            last = (px, Some(p));
            let e = cur[x as usize + 1];
            let r = (p[0] + e[0]).clamp(0.0, 255.0);
            let g = (p[1] + e[1]).clamp(0.0, 255.0);
            let b = (p[2] + e[2]).clamp(0.0, 255.0);
            let i = nearest(&pal, r, g, b);
            out.put_pixel(x, y, Luma([i as u8]));
            if dither {
                let err = [r - pal[i][0], g - pal[i][1], b - pal[i][2]];
                let xi = x as usize + 1;
                for c in 0..3 {
                    cur[xi + 1][c] += err[c] * 7.0 / 16.0;
                    next[xi - 1][c] += err[c] * 3.0 / 16.0;
                    next[xi][c] += err[c] * 5.0 / 16.0;
                    next[xi + 1][c] += err[c] * 1.0 / 16.0;
                }
            }
        }
        std::mem::swap(&mut cur, &mut next);
        next.iter_mut().for_each(|v| *v = [0.0; 3]);
    }
    out
}

/// RGB → indices of a grey palette by luminance (Rec. 601), dithered on that one channel.
/// `measured` holds greys, or nearly (the white of black and white panels is a little warm); its
/// first channel is taken.
pub fn quantize_grey(img: &RgbImage, measured: &[[u8; 3]], dither: bool) -> GrayImage {
    let (w, h) = img.dimensions();
    let pal: Vec<f32> = measured.iter().map(|c| c[0] as f32).collect();
    let near = |v: f32| (0..pal.len()).min_by(|a, b| (pal[*a] - v).abs().total_cmp(&(pal[*b] - v).abs())).unwrap_or(0);
    let mut out = GrayImage::new(w, h);
    let wu = w as usize;
    let mut cur = vec![0f32; wu + 2];
    let mut next = vec![0f32; wu + 2];
    for y in 0..h {
        for x in 0..w {
            let v = (luma(img.get_pixel(x, y)) + cur[x as usize + 1]).clamp(0.0, 255.0);
            let i = near(v);
            out.put_pixel(x, y, Luma([i as u8]));
            if dither {
                let err = v - pal[i];
                let xi = x as usize + 1;
                cur[xi + 1] += err * 7.0 / 16.0;
                next[xi - 1] += err * 3.0 / 16.0;
                next[xi] += err * 5.0 / 16.0;
                next[xi + 1] += err / 16.0;
            }
        }
        std::mem::swap(&mut cur, &mut next);
        next.iter_mut().for_each(|v| *v = 0.0);
    }
    out
}

/// Logical (as seen on the wall) → the panel's native landscape buffer.
pub fn to_native(idx: &GrayImage, mount: &str) -> GrayImage {
    match mount {
        "portrait_ccw" => imageops::rotate90(idx),
        "portrait_cw" => imageops::rotate270(idx),
        "landscape_flipped" => imageops::rotate180(idx),
        _ => idx.clone(),
    }
}

/// The inverse of `to_native`: what the panel's buffer holds, as seen on the wall.
pub fn from_native(idx: &GrayImage, mount: &str) -> GrayImage {
    match mount {
        "portrait_ccw" => imageops::rotate270(idx),
        "portrait_cw" => imageops::rotate90(idx),
        "landscape_flipped" => imageops::rotate180(idx),
        _ => idx.clone(),
    }
}

/// Ink indices → 4-bit indexed PNG with the pure ink colours.
pub fn png_indexed(idx: &GrayImage) -> Result<Vec<u8>> {
    let (w, h) = idx.dimensions();
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut buf, w, h);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Four);
        enc.set_palette(PURE.concat());
        enc.set_compression(png::Compression::Best);
        let mut wr = enc.write_header()?;
        let stride = w.div_ceil(2) as usize;
        let mut data = vec![0u8; stride * h as usize];
        for y in 0..h {
            for x in 0..w {
                let v = idx.get_pixel(x, y)[0].min(5);
                let i = y as usize * stride + (x / 2) as usize;
                data[i] |= if x % 2 == 0 { v << 4 } else { v };
            }
        }
        wr.write_image_data(&data)?;
    }
    Ok(buf)
}

/// What the panel will roughly look like: indices painted in the measured ink colours.
pub fn simulate(idx: &GrayImage, measured: &[[u8; 3]], max_side: u32) -> RgbImage {
    let (w, h) = idx.dimensions();
    let s = (max_side as f32 / w.max(h) as f32).min(1.0);
    let (sw, sh) = (((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1));
    let full = RgbImage::from_fn(w, h, |x, y| Rgb(measured[(idx.get_pixel(x, y)[0] as usize).min(measured.len() - 1)]));
    imageops::resize(&full, sw, sh, FilterType::Triangle)
}

pub fn jpeg(img: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality).encode_image(img)?;
    Ok(buf.into_inner())
}

pub struct Rendered {
    pub png: Vec<u8>,
    pub sim_jpeg: Vec<u8>,
}

/// The photo laid on the panel with the tone applied, before quantizing: for drawing on.
pub fn photo_canvas(path: &Path, crop: Option<Crop>, fit: &str, d: &Display, t: &Tone) -> Result<RgbImage> {
    let img = open_photo(path)?;
    let (tw, th) = d.logical_size();
    let fit = effective_fit(fit, crop, img.width(), img.height(), d);
    let bg = if d.background == "black" { [0, 0, 0] } else { [255, 255, 255] };
    let mut frame = compose(&img, tw, th, fit, crop, bg);
    apply_tone(&mut frame, t);
    into_ink_range(&mut frame, &t.measured);
    Ok(frame)
}

pub fn render_photo(path: &Path, crop: Option<Crop>, fit: &str, d: &Display, t: &Tone) -> Result<Rendered> {
    let frame = photo_canvas(path, crop, fit, d, t)?;
    let idx = quantize(&frame, &t.measured, t.dither != "none");
    finish(&idx, d, t)
}

pub fn finish(idx: &GrayImage, d: &Display, t: &Tone) -> Result<Rendered> {
    let native = to_native(idx, &d.mount);
    anyhow::ensure!(native.dimensions() == (NATIVE_W, NATIVE_H), "frame has the wrong size");
    Ok(Rendered { png: png_indexed(&native)?, sim_jpeg: jpeg(&simulate(idx, &t.measured, 900), 85)? })
}

/// An arrow that must point up on the wall, "UP" and the six inks: checks the mount setting.
pub fn test_pattern(d: &Display, t: &Tone) -> Result<Rendered> {
    let (tw, th) = d.logical_size();
    let mut idx = GrayImage::from_pixel(tw, th, Luma([1]));
    let mut rect = |x0: u32, y0: u32, x1: u32, y1: u32, v: u8| {
        for y in y0..y1.min(th) {
            for x in x0..x1.min(tw) {
                idx.put_pixel(x, y, Luma([v]));
            }
        }
    };
    let bar = th / 8;
    for i in 0..6u32 {
        rect(i * tw / 6, th - bar, (i + 1) * tw / 6, th, i as u8);
    }
    let cx = tw / 2;
    let top = th / 10;
    let size = tw.min(th) / 3;
    // arrow head as stacked rows
    for r in 0..size / 2 {
        rect(cx - r, top + r, cx + r + 1, top + r + 1, 0);
    }
    rect(cx - size / 8, top + size / 2, cx + size / 8, top + size + size / 3, 0);
    let s = (size / 12).max(8);
    let y0 = top + size + size / 2;
    let letters: [[&str; 5]; 2] = [["X.X", "X.X", "X.X", "X.X", "XXX"], ["XXX", "X.X", "XXX", "X..", "X.."]];
    let mut x0 = cx - 4 * s;
    for l in letters {
        for (r, row) in l.iter().enumerate() {
            for (c, ch) in row.chars().enumerate() {
                if ch == 'X' {
                    let (x, y) = (x0 + c as u32 * s, y0 + r as u32 * s);
                    rect(x, y, x + s, y + s, 3);
                }
            }
        }
        x0 += 4 * s;
    }
    for (x0, y0, x1, y1) in [(0, 0, tw, 8), (0, th - 8, tw, th), (0, 0, 8, th), (tw - 8, 0, tw, th)] {
        rect(x0, y0, x1, y1, 0);
    }
    finish(&idx, d, t)
}

pub fn thumbnail(path: &Path, side: u32) -> Result<Vec<u8>> {
    let img = open_photo(path)?;
    let (w, h) = img.dimensions();
    let s = (side as f32 / w.max(h) as f32).min(1.0);
    let small = imageops::thumbnail(&img, ((w as f32 * s) as u32).max(1), ((h as f32 * s) as u32).max(1));
    jpeg(&small, 80)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_is_fixed_and_clamped() {
        let c = fix_aspect(Crop { x: 0.8, y: 0.0, w: 0.5, h: 1.0 }, 4000, 3000, 1440, 2560);
        assert!(c.x + c.w <= 1.0001 && c.x >= 0.0);
        let ratio = (c.w * 4000.0) / (c.h * 3000.0);
        assert!((ratio - 1440.0 / 2560.0).abs() < 0.01, "{ratio}");
    }

    #[test]
    fn png_is_native_and_small() {
        let d = Display::default();
        let r = test_pattern(&d, &Tone::default()).unwrap();
        let dec = png::Decoder::new(Cursor::new(&r.png));
        let reader = dec.read_info().unwrap();
        let info = reader.info();
        assert_eq!((info.width, info.height), (NATIVE_W, NATIVE_H));
        assert!(r.png.len() < 200_000);
    }

    /// A warm grey table comes out nearly grey, not yellower; a strong colour stays strong, and
    /// a photo without any grey keeps its colours.
    #[test]
    fn a_colour_cast_is_taken_out_and_colours_stay() {
        let spread = |p: &Rgb<u8>| p.0.iter().max().unwrap() - p.0.iter().min().unwrap();
        // a table from dark to light under warm light, something orange beside it
        let scene = || RgbImage::from_fn(400, 100, |x, y| if x < 300 { let l = 0.1 + y as f32 / 100.0; Rgb([210.0, 200.0, 184.0].map(|v| (v * l) as u8)) } else { Rgb([200, 110, 40]) });
        let t = Tone { sharpen: 0.0, ..Tone::default() };
        let off = Tone { white_balance: 0.0, ..t.clone() };
        let (mut on, mut without) = (scene(), scene());
        apply_tone(&mut on, &t);
        apply_tone(&mut without, &off);
        let (a, b) = (spread(on.get_pixel(100, 50)), spread(without.get_pixel(100, 50)));
        assert!(b >= 15 && a * 2 < b, "the table is tinted by {a}, without balance by {b}");
        assert!(spread(on.get_pixel(350, 50)) > 150, "the orange faded: {:?}", on.get_pixel(350, 50));
        assert_eq!(balance(&RgbImage::from_pixel(50, 50, Rgb([220, 120, 40])), 1.0), [1.0; 3]);
        assert_eq!(balance(&scene(), 0.0), [1.0; 3]);
        // shown whole, the same photo is corrected as much, and its border stays white
        let mut whole = RgbImage::from_pixel(1400, 100, Rgb([255; 3]));
        imageops::replace(&mut whole, &scene(), 500, 0);
        for (a, b) in balance(&whole, 0.7).iter().zip(balance(&scene(), 0.7)) {
            assert!((a - b).abs() < 0.01, "{a} with a border, {b} without");
        }
        apply_tone(&mut whole, &Tone { exposure: 1.0, contrast: 1.0, ..t });
        assert_eq!(whole.get_pixel(10, 50).0, [255; 3]);
    }

    /// The library as the frame shows it, simulated: every photo in `RAHMEN_PHOTOS`, with the
    /// tone as it is, into `RAHMEN_OUT`:
    /// `RAHMEN_PHOTOS=dir RAHMEN_OUT=dir cargo test --release photo_examples -- --ignored`
    #[test]
    #[ignore]
    fn photo_examples() {
        let dir = |k: &str| std::path::PathBuf::from(std::env::var_os(k).expect(k));
        let d = Display { mount: "landscape".into(), ..Display::default() };
        let files: Vec<_> = std::fs::read_dir(dir("RAHMEN_PHOTOS")).unwrap().map(|e| e.unwrap().path()).collect();
        std::thread::scope(|s| {
            for part in files.chunks(files.len().div_ceil(4).max(1)) {
                let (d, out) = (&d, dir("RAHMEN_OUT"));
                s.spawn(move || {
                    for f in part {
                        let r = render_photo(f, None, "auto", d, &Tone::default()).unwrap();
                        std::fs::write(out.join(f.file_name().unwrap()), r.sim_jpeg).unwrap();
                    }
                });
            }
        });
    }

    /// What a colour area looks like from afar once dithered.
    fn seen(c: [u8; 3]) -> [f32; 3] {
        let m = &crate::settings::MEASURED;
        let q = quantize(&RgbImage::from_pixel(200, 200, Rgb(c)), m, true);
        let mut sum = [0f32; 3];
        for p in q.pixels() {
            for i in 0..3 {
                sum[i] += m[p[0] as usize][i] as f32 / q.len() as f32;
            }
        }
        sum
    }

    /// A bright blue sky has no mix of inks: it comes out as a blue one, not as white paper.
    #[test]
    fn a_bright_sky_stays_blue() {
        for sky in [[163, 213, 254], [185, 245, 255], [140, 190, 230]] {
            let s = seen(sky);
            assert!(s[2] - s[0] > 15.0, "{sky:?} came out as {s:?}");
        }
    }

    /// What the inks can mix is not changed, and white, black and the inks themselves come out
    /// without a single dot of another ink.
    #[test]
    fn printable_colours_are_kept_and_inks_stay_pure() {
        let m = &crate::settings::MEASURED;
        for c in [[128, 128, 128], [150, 110, 90], [110, 140, 190], [60, 70, 60]] {
            let s = seen(c);
            assert!((0..3).all(|i| (s[i] - c[i] as f32).abs() < 4.0), "{c:?} came out as {s:?}");
        }
        for (c, ink) in m.iter().copied().zip(0u8..).chain([([255; 3], 1), ([0; 3], 0)]) {
            let q = quantize(&RgbImage::from_pixel(300, 300, Rgb(c)), m, true);
            assert!(q.pixels().all(|p| p[0] == ink), "{c:?} is speckled");
        }
        // a border, tones laid into the range: still pure white paper, also with a tinted white
        let tinted = [[30, 28, 35], [236, 233, 224], [239, 222, 68], [178, 19, 24], [33, 87, 186], [18, 95, 32]];
        let mut border = RgbImage::from_pixel(300, 300, Rgb([255; 3]));
        into_ink_range(&mut border, &tinted);
        assert!(quantize(&border, &tinted, true).pixels().all(|p| p[0] == 1));
    }

    /// Nearly white (snow, noise on a white background) and nearly black stay clean.
    #[test]
    fn nearly_white_and_nearly_black_have_hardly_a_dot() {
        let m = &crate::settings::MEASURED;
        let others = |c: [u8; 3], ink: u8| {
            let mut img = RgbImage::from_pixel(300, 300, Rgb(c));
            into_ink_range(&mut img, m);
            quantize(&img, m, true).pixels().filter(|p| p[0] != ink).count() as f32 / 90_000.0
        };
        for c in [[255, 254, 255], [254, 255, 255], [250, 252, 255]] {
            assert!(others(c, 1) < 0.03, "{c:?}: {} of the dots are not white", others(c, 1));
        }
        for c in [[1, 0, 0], [0, 0, 1], [0, 1, 0]] {
            assert!(others(c, 0) < 0.03, "{c:?}: {} of the dots are not black", others(c, 0));
        }
    }

    /// A photo shown without the column is laid into the inks' range too, its border as well.
    #[test]
    fn a_photo_alone_keeps_to_the_inks_range() {
        let file = std::env::temp_dir().join(format!("rahmen-range-{}.png", rand::random::<u64>()));
        RgbImage::from_fn(300, 400, |x, _| Rgb([(x * 255 / 299) as u8; 3])).save(&file).unwrap();
        let d = Display { mount: "landscape".into(), ..Display::default() };
        let img = photo_canvas(&file, None, "whole", &d, &Tone::default()).unwrap();
        std::fs::remove_file(&file).ok();
        assert_eq!(img.get_pixel(0, 0).0, crate::settings::MEASURED[1]);
        assert!(img.pixels().all(|p| (25..=232).contains(&p[0])));
    }

    /// Inks that span no solid are dithered as they are.
    #[test]
    fn flat_ink_sets_have_no_gamut() {
        assert!(Gamut::new(&[[0; 3], [255; 3]]).is_none());
        assert!(Gamut::new(&[[0; 3], [255; 3], [200, 0, 0]]).is_none());
        assert!(Gamut::new(&[[0; 3], [255; 3], [85; 3], [170; 3]]).is_none());
    }

    #[test]
    fn quantize_uses_only_six_inks() {
        let img = RgbImage::from_fn(64, 64, |x, y| Rgb([(x * 4) as u8, (y * 4) as u8, 128]));
        let q = quantize(&img, &crate::settings::MEASURED, true);
        assert!(q.pixels().all(|p| p[0] < 6));
        let used: std::collections::HashSet<u8> = q.pixels().map(|p| p[0]).collect();
        assert!(used.len() >= 4);
    }
}

#[cfg(test)]
mod large_jpeg_tests {
    use super::*;

    fn too_large(r: Result<(RgbImage, (u32, u32))>) -> bool {
        r.is_err_and(|e| e.downcast_ref::<TooLarge>().is_some())
    }

    /// SOI, a frame header (`sof` marker) of w × h with three components, a scan header.
    fn header(prefix: &[u8], sof: u8, w: u16, h: u16) -> Vec<u8> {
        let mut b = vec![0xFF, 0xD8];
        b.extend(prefix);
        b.extend([0xFF, sof, 0x00, 17, 8]);
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend([3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0]);
        b.extend([0xFF, 0xDA, 0x00, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
        b.extend([0xFF, 0xD9]);
        b
    }

    /// A lossless JPEG decodes at full size whatever is asked: refused before decoding.
    #[test]
    fn a_large_lossless_jpeg_is_refused() {
        assert!(too_large(open_large_jpeg(&header(&[], 0xC3, 12000, 12000))));
    }

    /// The bound comes from the frame the decoder read, not from a header found elsewhere:
    /// fill bytes before the real frame and a small fake one in an APP1 segment change nothing.
    #[test]
    fn a_progressive_jpeg_is_bounded_by_its_real_frame() {
        let mut app1 = vec![0xFF, 0xE1, 0x00, 21];
        app1.extend([0xFF, 0xC2, 0x00, 17, 8, 0, 8, 0, 8, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
        let mut prefix = app1;
        prefix.push(0xFF); // a fill byte: "FF FF C2"
        assert!(too_large(open_large_jpeg(&header(&prefix, 0xC2, 16000, 4000))));
        assert_eq!(progressive_bound(16000, 4000, 3), 3 * 2000 * 500 * 128);
        assert!(progressive_bound(16000, 4000, 3) > MAX_ALLOC / 2);
    }
}
