"""Turn a photo into a frame for the panel.

Pipeline: open (EXIF-rotated) -> crop or fit to the logical size -> tone for the
dark Spectra 6 inks -> Floyd-Steinberg dither against the MEASURED ink colours ->
write the six PURE colours as an indexed PNG -> rotate into the panel's native
2560x1440 landscape buffer. The panel app paints that PNG pixel for pixel.

Kept to the Pillow API of Debian Bookworm (Pillow 9.4), the Pi's system package.
"""
import io

from PIL import Image, ImageDraw, ImageEnhance, ImageFilter, ImageOps

from .settings import INKS, MOUNTS, PURE

try:  # optional: iPhone HEIC files, if pillow-heif is installed
    from pillow_heif import register_heif_opener  # type: ignore
    register_heif_opener()
except Exception:  # pragma: no cover
    pass

NATIVE_W, NATIVE_H = 2560, 1440


def open_photo(path, box=None):
    img = Image.open(path)
    if box and img.format == "JPEG":
        img.draft("RGB", box)  # decode at a reduced scale when the file is much bigger: faster on a Pi
    img = ImageOps.exif_transpose(img)
    if img.mode != "RGB":
        if img.mode in ("RGBA", "LA", "P"):
            img = img.convert("RGBA")
            bg = Image.new("RGB", img.size, (255, 255, 255))
            bg.paste(img, mask=img.split()[-1])
            img = bg
        else:
            img = img.convert("RGB")
    return img


def crop_loss(w, h, tw, th):
    """Share of the photo lost when it is cropped to fill tw x th."""
    a, t = w / h, tw / th
    return 1 - (t / a if a > t else a / t)


def compose(img, tw, th, fit="auto", focus=(0.5, 0.5), crop_limit=0.35, background="#ffffff"):
    w, h = img.size
    if fit == "auto":
        fit = "fill" if crop_loss(w, h, tw, th) <= crop_limit else "fit"
    if fit == "fill":
        s = max(tw / w, th / h)
        sw, sh = max(tw, round(w * s)), max(th, round(h * s))
        img = img.resize((sw, sh), Image.Resampling.LANCZOS)
        fx, fy = focus
        left = min(max(0, round(fx * sw - tw / 2)), sw - tw)
        top = min(max(0, round(fy * sh - th / 2)), sh - th)
        return img.crop((left, top, left + tw, top + th))
    s = min(tw / w, th / h)
    sw, sh = max(1, round(w * s)), max(1, round(h * s))
    canvas = Image.new("RGB", (tw, th), background)
    canvas.paste(img.resize((sw, sh), Image.Resampling.LANCZOS), ((tw - sw) // 2, (th - sh) // 2))
    return canvas


def _scurve_lut(strength):
    lut = []
    for i in range(256):
        x = i / 255
        smooth = x * x * (3 - 2 * x)
        lut.append(round(255 * ((1 - strength) * x + strength * smooth)))
    return lut * 3


def apply_tone(img, tone):
    if tone.get("autocontrast"):
        img = ImageOps.autocontrast(img, cutoff=0.5, preserve_tone=True)
    if tone.get("exposure", 1) != 1:
        img = ImageEnhance.Brightness(img).enhance(float(tone["exposure"]))
    if tone.get("contrast", 1) != 1:
        img = ImageEnhance.Contrast(img).enhance(float(tone["contrast"]))
    if tone.get("saturation", 1) != 1:
        img = ImageEnhance.Color(img).enhance(float(tone["saturation"]))
    s = float(tone.get("scurve", 0) or 0)
    if s > 0:
        img = img.point(_scurve_lut(min(1.0, s)))
    sh = float(tone.get("sharpen", 0) or 0)
    if sh > 0:
        img = img.filter(ImageFilter.UnsharpMask(radius=2, percent=int(150 * sh), threshold=3))
    return img


def _palette_image(colours):
    flat = []
    for name in INKS:
        flat += list(colours[name])
    flat += list(colours[INKS[0]]) * (256 - len(INKS))  # pad with ink 0 so stray indices are still black
    pal = Image.new("P", (1, 1))
    pal.putpalette(flat)
    return pal


def quantize(img, tone):
    """RGB -> 'P' image whose indices 0..5 are the inks, palette = pure colours."""
    measured = tone.get("measured") or {}
    dither = Image.Dither.FLOYDSTEINBERG if tone.get("dither", "floyd") == "floyd" else Image.Dither.NONE
    q = img.quantize(palette=_palette_image(measured), dither=dither)
    q = q.point([i if i < len(INKS) else 0 for i in range(256)])  # padding entries -> black
    flat = []
    for name in INKS:
        flat += PURE[name]
    q.putpalette(flat)
    return q


def to_native(img, mount):
    op = MOUNTS[mount][3]
    if op:
        img = img.transpose(getattr(Image.Transpose, op))
    if img.size != (NATIVE_W, NATIVE_H):
        raise ValueError(f"frame is {img.size}, the panel needs {NATIVE_W}x{NATIVE_H}")
    return img


def logical_size(mount):
    return MOUNTS[mount][1], MOUNTS[mount][2]


def render_frame(path, photo, display, tone):
    """Returns (native indexed image, logical indexed image)."""
    tw, th = logical_size(display["mount"])
    img = open_photo(path, box=(max(tw, th), max(tw, th)))
    fit = photo.get("fit") or "auto"
    if fit == "auto":
        fit = display.get("default_fit", "auto")
    img = compose(img, tw, th, fit=fit, focus=(photo.get("focus_x", 0.5), photo.get("focus_y", 0.5)),
                  crop_limit=float(display.get("auto_crop_limit", 0.35)),
                  background=display.get("background", "#ffffff"))
    img = apply_tone(img, tone)
    logical = quantize(img, tone)
    return to_native(logical, display["mount"]), logical


def simulate(logical, tone, max_side=900):
    """What the panel will roughly look like: indices painted in the measured ink colours."""
    sim = logical.copy()
    flat = []
    for name in INKS:
        flat += list((tone.get("measured") or PURE)[name])
    sim.putpalette(flat)
    sim = sim.convert("RGB")
    sim.thumbnail((max_side, max_side), Image.Resampling.LANCZOS)
    return sim


def png_bytes(img):
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def jpeg_bytes(img, quality=85):
    buf = io.BytesIO()
    img.convert("RGB").save(buf, "JPEG", quality=quality)
    return buf.getvalue()


def test_pattern(mount):
    """An arrow that must point up on the wall, plus the six inks. Checks the mount setting."""
    tw, th = logical_size(mount)
    img = Image.new("RGB", (tw, th), (255, 255, 255))
    d = ImageDraw.Draw(img)
    bar_h = th // 8
    for i, name in enumerate(INKS):
        d.rectangle([i * tw // 6, th - bar_h, (i + 1) * tw // 6, th], fill=tuple(PURE[name]))
    cx, top, size = tw // 2, th // 10, min(tw, th) // 3
    d.polygon([(cx, top), (cx - size // 2, top + size // 2), (cx + size // 2, top + size // 2)], fill=(0, 0, 0))
    d.rectangle([cx - size // 8, top + size // 2, cx + size // 8, top + size + size // 3], fill=(0, 0, 0))
    # "UP" in blocks, so it needs no font file
    s = max(8, size // 12)
    y0 = top + size + size // 2
    letters = {"U": ["X.X", "X.X", "X.X", "X.X", "XXX"], "P": ["XXX", "X.X", "XXX", "X..", "X.."]}
    x0 = cx - 4 * s
    for ch in "UP":
        for r, row in enumerate(letters[ch]):
            for c, cell in enumerate(row):
                if cell == "X":
                    d.rectangle([x0 + c * s, y0 + r * s, x0 + (c + 1) * s - 1, y0 + (r + 1) * s - 1], fill=(255, 0, 0))
        x0 += 4 * s
    d.rectangle([0, 0, tw - 1, th - 1], outline=(0, 0, 0), width=8)
    logical = quantize(img, {"dither": "none", "measured": PURE})
    return to_native(logical, mount), logical


def thumbnail_bytes(path, side=400):
    img = open_photo(path, box=(side, side))
    img.thumbnail((side, side), Image.Resampling.LANCZOS)
    return jpeg_bytes(img, 80)

