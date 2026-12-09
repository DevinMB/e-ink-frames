"""E Ink Spectra 6 (E6) 6-color image processing & Floyd-Steinberg dithering.

Produces:
  1. Cropped RGB JPEG (for gallery original toggle)
  2. Calibrated Spectra 6 pigment preview PNG (accurate e-ink paper look)
  3. Native 4-bit packed Spectra 6 E6 binary (192,000 bytes for 800x480)
  4. Gzip-compressed E6 binary (~70-120 KB for ESP32-S3 16MB LittleFS)
"""

from __future__ import annotations

import gzip
import hashlib
import io
from dataclasses import dataclass

import numpy as np
from PIL import Image, ImageEnhance, ImageOps

PANEL_LANDSCAPE = (800, 480)
PANEL_PORTRAIT = (480, 800)

# Hardware Spectra 6 (E6) 4-bit pixel codes (Seeed / Waveshare 7.3" E6 standard):
# 0x0: Black, 0x1: White, 0x2: Yellow, 0x3: Red, 0x5: Blue, 0x6: Green
E6_CODES = np.array([0x0, 0x1, 0x2, 0x3, 0x5, 0x6], dtype=np.uint8)

# Idealized quantization palette (tuned for strong color separation in Floyd-Steinberg)
QUANT_PALETTE = np.array(
    [
        [20, 20, 20],       # Black
        [242, 240, 234],    # White (warm paper)
        [238, 212, 32],     # Yellow
        [195, 42, 34],      # Red
        [34, 82, 178],      # Blue
        [44, 134, 62],      # Green
    ],
    dtype=np.float32,
)

# Realistic E Ink Spectra 6 reflective pigment preview palette
PREVIEW_PALETTE = np.array(
    [
        [28, 28, 30],       # Black pigment
        [239, 236, 228],    # Matte off-white paper
        [232, 206, 52],     # Warm Spectra yellow
        [184, 52, 42],      # Deep Spectra red
        [44, 88, 166],      # Cobalt Spectra blue
        [52, 126, 70],      # Botanical Spectra green
    ],
    dtype=np.uint8,
)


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
    orientation: str,
    crop_x: float,
    crop_y: float,
    crop_w: float,
    crop_h: float,
) -> Image.Image:
    img = ImageOps.exif_transpose(img).convert("RGB")
    iw, ih = img.size

    # Clamp normalized crop rectangle
    cx = max(0.0, min(1.0, crop_x))
    cy = max(0.0, min(1.0, crop_y))
    cw = max(0.05, min(1.0 - cx, crop_w))
    ch = max(0.05, min(1.0 - cy, crop_h))

    left = int(round(cx * iw))
    top = int(round(cy * ih))
    right = max(left + 1, int(round((cx + cw) * iw)))
    bottom = max(top + 1, int(round((cy + ch) * ih)))

    cropped = img.crop((left, top, right, bottom))
    target_size = PANEL_PORTRAIT if orientation == "portrait" else PANEL_LANDSCAPE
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


def _build_palette_image() -> Image.Image:
    pal_img = Image.new("P", (1, 1))
    flat: list[int] = []
    for rgb in QUANT_PALETTE.astype(np.uint8).tolist():
        flat.extend(rgb)
    # Pad remaining 250 palette entries with the first color (black)
    # so Pillow's C quantizer only ever maps to our 6 exact Spectra 6 colors.
    flat.extend(flat[:3] * (256 - 6))
    pal_img.putpalette(flat)
    return pal_img


_PALETTE_IMG = _build_palette_image()


def floyd_steinberg_spectra6(img: Image.Image) -> tuple[np.ndarray, Image.Image]:
    """Dither RGB image onto the 6-color Spectra 6 palette using C-speed Floyd-Steinberg."""
    quantized = img.quantize(palette=_PALETTE_IMG, dither=Image.Dither.FLOYDSTEINBERG)
    indices = np.asarray(quantized, dtype=np.uint8)
    # Any padded index >= 6 maps back to black (0)
    indices = np.where(indices < 6, indices, 0).astype(np.uint8)
    preview_rgb = PREVIEW_PALETTE[indices]
    preview_img = Image.fromarray(preview_rgb, mode="RGB")
    return indices, preview_img


def pack_e6_nibbles(indices: np.ndarray, orientation: str) -> bytes:
    """Pack palette indices into native 800x480 4-bit Spectra 6 byte stream.

    Portrait images (480x800) are rotated 90 degrees CCW into the physical
    800x480 panel memory layout so the ESP32 can stream bytes straight over SPI.
    """
    if orientation == "portrait" and indices.shape == (800, 480):
        indices = np.rot90(indices, k=1)

    codes = E6_CODES[indices].reshape(-1)
    packed = ((codes[0::2] << 4) | (codes[1::2] & 0x0F)).astype(np.uint8)
    return packed.tobytes()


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
) -> ProcessedPhoto:
    with Image.open(io.BytesIO(raw_bytes)) as src:
        fitted = _crop_and_resize(src, orientation, crop_x, crop_y, crop_w, crop_h)

    orig_buf = io.BytesIO()
    fitted.save(orig_buf, format="JPEG", quality=90, optimize=True)
    original_jpeg = orig_buf.getvalue()

    tuned = _apply_enhancements(fitted, brightness=brightness, contrast=contrast, saturation=saturation)
    indices, preview_img = floyd_steinberg_spectra6(tuned)

    prev_buf = io.BytesIO()
    preview_img.save(prev_buf, format="PNG", optimize=True)
    preview_png = prev_buf.getvalue()

    eink_bin = pack_e6_nibbles(indices, orientation)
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
