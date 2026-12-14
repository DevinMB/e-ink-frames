"""Display-agnostic e-ink image processing, Floyd-Steinberg dithering, and caption placard rendering.

Produces:
  1. Cropped RGB JPEG (preserved clean for re-rendering notes/captions or original toggle)
  2. Calibrated pigment preview PNG (accurate e-ink paper look for the frame's display profile)
  3. Hardware-native packed e-ink binary (.bin) + gzip-compressed payload (.bin.gz)
"""

from __future__ import annotations

import gzip
import hashlib
import io
from dataclasses import dataclass

import numpy as np
from PIL import Image, ImageDraw, ImageEnhance, ImageFont, ImageOps

from . import displays

PANEL_LANDSCAPE = (800, 480)
PANEL_PORTRAIT = (480, 800)


@dataclass
class ProcessedPhoto:
    width: int
    height: int
    original_jpeg: bytes
    preview_png: bytes
    eink_bin: bytes
    eink_gz: bytes
    sha256: str


def _crop_and_resize(
    img: Image.Image,
    profile: displays.DisplayProfile,
    orientation: str,
    crop_x: float,
    crop_y: float,
    crop_w: float,
    crop_h: float,
) -> Image.Image:
    img = ImageOps.exif_transpose(img).convert("RGB")
    iw, ih = img.size

    cx = max(0.0, min(1.0, crop_x))
    cy = max(0.0, min(1.0, crop_y))
    cw = max(0.05, min(1.0 - cx, crop_w))
    ch = max(0.05, min(1.0 - cy, crop_h))

    left = int(round(cx * iw))
    top = int(round(cy * ih))
    right = max(left + 1, int(round((cx + cw) * iw)))
    bottom = max(top + 1, int(round((cy + ch) * ih)))

    cropped = img.crop((left, top, right, bottom))
    target_size = (profile.height, profile.width) if orientation == "portrait" else (profile.width, profile.height)
    return ImageOps.fit(cropped, target_size, method=Image.Resampling.LANCZOS)


def _apply_enhancements(
    img: Image.Image,
    brightness: float = 1.0,
    contrast: float = 1.08,
    saturation: float = 1.25,
) -> Image.Image:
    if abs(brightness - 1.0) > 1e-3:
        img = ImageEnhance.Brightness(img).enhance(max(0.4, min(1.8, brightness)))
    if abs(contrast - 1.0) > 1e-3:
        img = ImageEnhance.Contrast(img).enhance(max(0.5, min(1.8, contrast)))
    if abs(saturation - 1.0) > 1e-3:
        img = ImageEnhance.Color(img).enhance(max(0.0, min(2.2, saturation)))
    return img


def render_note_placard(img: Image.Image, note_text: str) -> Image.Image:
    """Overlay a clean museum-placard message strip along the bottom edge of the image."""
    clean = " ".join(note_text.strip().split())
    if not clean:
        return img

    out = img.copy()
    w, h = out.size
    bar_h = max(34, min(68, int(round(h * 0.088))))
    font_size = max(15, min(30, int(round(bar_h * 0.48))))

    try:
        font = ImageFont.load_default(size=font_size)
    except TypeError:
        font = ImageFont.load_default()

    draw = ImageDraw.Draw(out)
    y0 = h - bar_h
    # Matte paper placard + 2px crisp dark hairline divider
    draw.rectangle([0, y0, w, h], fill=(244, 241, 234))
    draw.rectangle([0, y0, w, y0 + 2], fill=(28, 28, 30))

    # Truncate cleanly with ellipsis if note exceeds placard width
    max_text_w = w - 28
    display_text = clean
    while len(display_text) > 4:
        bbox = draw.textbbox((0, 0), display_text, font=font)
        if (bbox[2] - bbox[0]) <= max_text_w:
            break
        display_text = display_text[:-2].rstrip() + "…"

    bbox = draw.textbbox((0, 0), display_text, font=font)
    tw = bbox[2] - bbox[0]
    th = bbox[3] - bbox[1]
    tx = max(14, (w - tw) // 2)
    ty = y0 + max(4, (bar_h - th) // 2) - bbox[1]
    draw.text((tx, ty), display_text, fill=(24, 24, 26), font=font)
    return out


def dither_for_profile(img: Image.Image, profile: displays.DisplayProfile) -> tuple[np.ndarray, Image.Image]:
    """Dither an RGB image onto the display profile's calibrated palette using Floyd-Steinberg."""
    pal_img = displays.palette_image_for(profile)
    quantized = img.quantize(palette=pal_img, dither=Image.Dither.FLOYDSTEINBERG)
    indices = np.asarray(quantized, dtype=np.uint8)
    n_colors = len(profile.quant_palette)
    indices = np.where(indices < n_colors, indices, 0).astype(np.uint8)
    preview_lut = np.array(profile.preview_palette, dtype=np.uint8)
    preview_rgb = preview_lut[indices]
    preview_img = Image.fromarray(preview_rgb, mode="RGB")
    return indices, preview_img


def process_photo_bytes(
    raw_bytes: bytes,
    orientation: str = "landscape",
    crop_x: float = 0.0,
    crop_y: float = 0.0,
    crop_w: float = 1.0,
    crop_h: float = 1.0,
    brightness: float = 1.0,
    contrast: float = 1.08,
    saturation: float = 1.25,
    display_profile: str = "spectra6_73",
    note_text: str = "",
) -> ProcessedPhoto:
    profile = displays.get_profile(display_profile)
    with Image.open(io.BytesIO(raw_bytes)) as src:
        fitted = _crop_and_resize(src, profile, orientation, crop_x, crop_y, crop_w, crop_h)

    orig_buf = io.BytesIO()
    fitted.save(orig_buf, format="JPEG", quality=90, optimize=True)
    original_jpeg = orig_buf.getvalue()

    tuned = _apply_enhancements(fitted, brightness=brightness, contrast=contrast, saturation=saturation)
    if note_text.strip():
        tuned = render_note_placard(tuned, note_text)

    indices, preview_img = dither_for_profile(tuned, profile)

    prev_buf = io.BytesIO()
    preview_img.save(prev_buf, format="PNG", optimize=True)
    preview_png = prev_buf.getvalue()

    eink_bin = displays.pack_indices(indices, profile, orientation)
    eink_gz = gzip.compress(eink_bin, compresslevel=9)
    digest = hashlib.sha256(eink_bin).hexdigest()

    return ProcessedPhoto(
        width=fitted.width,
        height=fitted.height,
        original_jpeg=original_jpeg,
        preview_png=preview_png,
        eink_bin=eink_bin,
        eink_gz=eink_gz,
        sha256=digest,
    )
