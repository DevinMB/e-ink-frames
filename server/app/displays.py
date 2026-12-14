"""Display-agnostic e-ink panel registry for FrameHub.

Supports multiple e-ink sizes, aspect ratios, pigment palettes, and binary pack formats
so each frame automatically gets the right crop ratio, live dithering preview, and
hardware-ready binary stream.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

import numpy as np
from PIL import Image


@dataclass(frozen=True)
class DisplayProfile:
    id: str
    name: str
    short_name: str
    width: int
    height: int
    bpp: int  # 4 = 4-bit nibble packed, 1 = 1-bit monochrome MSB-first
    codes: tuple[int, ...]
    quant_palette: tuple[tuple[int, int, int], ...]
    preview_palette: tuple[tuple[int, int, int], ...]
    supports_color: bool = True

    def to_public_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "short_name": self.short_name,
            "width": self.width,
            "height": self.height,
            "bpp": self.bpp,
            "supports_color": self.supports_color,
            "quant_palette": [list(c) for c in self.quant_palette],
            "preview_palette": [list(c) for c in self.preview_palette],
        }


_SPECTRA6_CODES = (0x0, 0x1, 0x2, 0x3, 0x5, 0x6)
_SPECTRA6_QUANT = (
    (20, 20, 20),     # Black
    (242, 240, 234),  # White
    (238, 212, 32),   # Yellow
    (195, 42, 34),    # Red
    (34, 82, 178),    # Blue
    (44, 134, 62),    # Green
)
_SPECTRA6_PREVIEW = (
    (28, 28, 30),
    (239, 236, 228),
    (232, 206, 52),
    (184, 52, 42),
    (44, 88, 166),
    (52, 126, 70),
)

DISPLAY_PROFILES: dict[str, DisplayProfile] = {
    "spectra6_73": DisplayProfile(
        id="spectra6_73",
        name='7.3" E Ink Spectra 6 (800×480)',
        short_name='7.3" Spectra 6',
        width=800,
        height=480,
        bpp=4,
        codes=_SPECTRA6_CODES,
        quant_palette=_SPECTRA6_QUANT,
        preview_palette=_SPECTRA6_PREVIEW,
        supports_color=True,
    ),
    "spectra6_133": DisplayProfile(
        id="spectra6_133",
        name='13.3" E Ink Spectra 6 (1600×1200)',
        short_name='13.3" Spectra 6',
        width=1600,
        height=1200,
        bpp=4,
        codes=_SPECTRA6_CODES,
        quant_palette=_SPECTRA6_QUANT,
        preview_palette=_SPECTRA6_PREVIEW,
        supports_color=True,
    ),
    "spectra6_40": DisplayProfile(
        id="spectra6_40",
        name='4.0" E Ink Spectra 6 (600×400)',
        short_name='4.0" Spectra 6',
        width=600,
        height=400,
        bpp=4,
        codes=_SPECTRA6_CODES,
        quant_palette=_SPECTRA6_QUANT,
        preview_palette=_SPECTRA6_PREVIEW,
        supports_color=True,
    ),
    "acep_73": DisplayProfile(
        id="acep_73",
        name='7.3" ACeP 7-Color Gallery (800×480)',
        short_name='7.3" 7-Color',
        width=800,
        height=480,
        bpp=4,
        codes=(0x0, 0x1, 0x2, 0x3, 0x4, 0x5, 0x6),
        quant_palette=(
            (22, 22, 22),
            (240, 238, 232),
            (48, 132, 62),
            (36, 78, 174),
            (196, 44, 36),
            (236, 210, 36),
            (228, 122, 34),
        ),
        preview_palette=(
            (30, 30, 32),
            (236, 233, 226),
            (54, 124, 68),
            (46, 86, 162),
            (182, 54, 46),
            (228, 202, 54),
            (218, 120, 44),
        ),
        supports_color=True,
    ),
    "mono_75": DisplayProfile(
        id="mono_75",
        name='7.5" Monochrome E-Paper (800×480)',
        short_name='7.5" Mono',
        width=800,
        height=480,
        bpp=1,
        codes=(0x0, 0x1),
        quant_palette=((20, 20, 20), (242, 240, 234)),
        preview_palette=((28, 28, 30), (238, 235, 228)),
        supports_color=False,
    ),
    "tricolor_75": DisplayProfile(
        id="tricolor_75",
        name='7.5" Tri-Color B/W/Red (800×480)',
        short_name='7.5" B/W/Red',
        width=800,
        height=480,
        bpp=4,
        codes=(0x0, 0x1, 0x3),
        quant_palette=((20, 20, 20), (242, 240, 234), (195, 42, 34)),
        preview_palette=((28, 28, 30), (239, 236, 228), (184, 52, 42)),
        supports_color=True,
    ),
}

_PALETTE_IMG_CACHE: dict[str, Image.Image] = {}


def get_profile(profile_id: str | None) -> DisplayProfile:
    if profile_id and profile_id in DISPLAY_PROFILES:
        return DISPLAY_PROFILES[profile_id]
    return DISPLAY_PROFILES["spectra6_73"]


def list_profiles() -> list[dict[str, Any]]:
    return [p.to_public_dict() for p in DISPLAY_PROFILES.values()]


def palette_image_for(profile: DisplayProfile) -> Image.Image:
    cached = _PALETTE_IMG_CACHE.get(profile.id)
    if cached is not None:
        return cached
    pal_img = Image.new("P", (1, 1))
    flat: list[int] = []
    for rgb in profile.quant_palette:
        flat.extend(rgb)
    n = len(profile.quant_palette)
    flat.extend(flat[:3] * (256 - n))
    pal_img.putpalette(flat)
    _PALETTE_IMG_CACHE[profile.id] = pal_img
    return pal_img


def pack_indices(indices: np.ndarray, profile: DisplayProfile, orientation: str) -> bytes:
    """Pack palette indices into hardware-native binary format for any display profile."""
    if orientation == "portrait" and indices.shape == (profile.width, profile.height):
        indices = np.rot90(indices, k=1)

    codes_arr = np.array(profile.codes, dtype=np.uint8)
    codes = codes_arr[indices].reshape(-1)
    if profile.bpp == 1:
        # 1-bit monochrome MSB-first (1 = White, 0 = Black)
        bits = (codes & 0x01).astype(np.uint8)
        return np.packbits(bits).tobytes()
    packed = ((codes[0::2] << 4) | (codes[1::2] & 0x0F)).astype(np.uint8)
    return packed.tobytes()
