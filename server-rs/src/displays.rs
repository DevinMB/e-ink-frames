//! Display-agnostic e-ink panel registry for FrameHub.

use serde::Serialize;

#[derive(Clone, Copy)]
pub struct DisplayProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub short_name: &'static str,
    pub width: u32,
    pub height: u32,
    pub bpp: u8, // 4 = 4-bit nibble packed, 1 = 1-bit MSB-first monochrome
    pub codes: &'static [u8],
    pub quant_palette: &'static [[u8; 3]],
    pub preview_palette: &'static [[u8; 3]],
    pub supports_color: bool,
}

#[derive(Serialize)]
pub struct PublicDisplayProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub short_name: &'static str,
    pub width: u32,
    pub height: u32,
    pub bpp: u8,
    pub supports_color: bool,
    pub quant_palette: Vec<[u8; 3]>,
    pub preview_palette: Vec<[u8; 3]>,
}

impl DisplayProfile {
    pub fn to_public(&self) -> PublicDisplayProfile {
        PublicDisplayProfile {
            id: self.id,
            name: self.name,
            short_name: self.short_name,
            width: self.width,
            height: self.height,
            bpp: self.bpp,
            supports_color: self.supports_color,
            quant_palette: self.quant_palette.to_vec(),
            preview_palette: self.preview_palette.to_vec(),
        }
    }
}

const SPECTRA6_CODES: &[u8] = &[0x0, 0x1, 0x2, 0x3, 0x5, 0x6];
// Spectra 6 palette = what the panel *actually shows*, not idealized RGB.
// Source: community colorimetry of the Waveshare PhotoPainter Spectra 6 panel
// (aitjcize/esp32-photoframe MEASURED_PALETTE: black 2,2,2 · white 179,182,171 ·
// yellow 201,184,0 · red 117,10,0 · blue 0,47,107 · green 33,69,40), white-balanced so
// the paper white maps to a warm display white (von Kries per-channel scaling) — the
// eye adapts to the panel's white the same way. Real panel blues/greens are far darker
// than the old idealized values, which is why foliage used to dither to near-black.
// Used for both dithering decisions and the in-app preview, so the preview is honest.
const SPECTRA6_QUANT: &[[u8; 3]] = &[
    [3, 3, 3],
    [240, 238, 230],
    [255, 241, 0],
    [157, 13, 0],
    [0, 61, 144],
    [44, 90, 54],
];
const SPECTRA6_PREVIEW: &[[u8; 3]] = SPECTRA6_QUANT;

const ACEP_CODES: &[u8] = &[0x0, 0x1, 0x2, 0x3, 0x4, 0x5, 0x6];
const ACEP_QUANT: &[[u8; 3]] = &[
    [22, 22, 22],
    [240, 238, 232],
    [48, 132, 62],
    [36, 78, 174],
    [196, 44, 36],
    [236, 210, 36],
    [228, 122, 34],
];
const ACEP_PREVIEW: &[[u8; 3]] = &[
    [30, 30, 32],
    [236, 233, 226],
    [54, 124, 68],
    [46, 86, 162],
    [182, 54, 46],
    [228, 202, 54],
    [218, 120, 44],
];

const MONO_CODES: &[u8] = &[0x0, 0x1];
const MONO_QUANT: &[[u8; 3]] = &[[20, 20, 20], [242, 240, 234]];
const MONO_PREVIEW: &[[u8; 3]] = &[[28, 28, 30], [238, 235, 228]];

const TRICOLOR_CODES: &[u8] = &[0x0, 0x1, 0x3];
const TRICOLOR_QUANT: &[[u8; 3]] = &[[20, 20, 20], [242, 240, 234], [195, 42, 34]];
const TRICOLOR_PREVIEW: &[[u8; 3]] = &[[28, 28, 30], [239, 236, 228], [184, 52, 42]];

pub static PROFILES: &[DisplayProfile] = &[
    DisplayProfile {
        id: "spectra6_73",
        name: "7.3\" E Ink Spectra 6 (800×480)",
        short_name: "7.3\" Spectra 6",
        width: 800,
        height: 480,
        bpp: 4,
        codes: SPECTRA6_CODES,
        quant_palette: SPECTRA6_QUANT,
        preview_palette: SPECTRA6_PREVIEW,
        supports_color: true,
    },
    DisplayProfile {
        id: "spectra6_133",
        name: "13.3\" E Ink Spectra 6 (1600×1200)",
        short_name: "13.3\" Spectra 6",
        width: 1600,
        height: 1200,
        bpp: 4,
        codes: SPECTRA6_CODES,
        quant_palette: SPECTRA6_QUANT,
        preview_palette: SPECTRA6_PREVIEW,
        supports_color: true,
    },
    DisplayProfile {
        id: "spectra6_40",
        name: "4.0\" E Ink Spectra 6 (600×400)",
        short_name: "4.0\" Spectra 6",
        width: 600,
        height: 400,
        bpp: 4,
        codes: SPECTRA6_CODES,
        quant_palette: SPECTRA6_QUANT,
        preview_palette: SPECTRA6_PREVIEW,
        supports_color: true,
    },
    DisplayProfile {
        id: "acep_73",
        name: "7.3\" ACeP 7-Color Gallery (800×480)",
        short_name: "7.3\" 7-Color",
        width: 800,
        height: 480,
        bpp: 4,
        codes: ACEP_CODES,
        quant_palette: ACEP_QUANT,
        preview_palette: ACEP_PREVIEW,
        supports_color: true,
    },
    DisplayProfile {
        id: "mono_75",
        name: "7.5\" Monochrome E-Paper (800×480)",
        short_name: "7.5\" Mono",
        width: 800,
        height: 480,
        bpp: 1,
        codes: MONO_CODES,
        quant_palette: MONO_QUANT,
        preview_palette: MONO_PREVIEW,
        supports_color: false,
    },
    DisplayProfile {
        id: "tricolor_75",
        name: "7.5\" Tri-Color B/W/Red (800×480)",
        short_name: "7.5\" B/W/Red",
        width: 800,
        height: 480,
        bpp: 4,
        codes: TRICOLOR_CODES,
        quant_palette: TRICOLOR_QUANT,
        preview_palette: TRICOLOR_PREVIEW,
        supports_color: true,
    },
];

pub fn get_profile(id: Option<&str>) -> &'static DisplayProfile {
    if let Some(key) = id {
        if let Some(p) = PROFILES.iter().find(|p| p.id == key) {
            return p;
        }
    }
    &PROFILES[0]
}

pub fn list_profiles() -> Vec<PublicDisplayProfile> {
    PROFILES.iter().map(|p| p.to_public()).collect()
}

/// Pack quantized palette indices into hardware-native binary format.
/// If orientation == "portrait" (indices shaped portrait: width=profile.height, height=profile.width),
/// rotates 90° CCW into the panel's native landscape scan order.
pub fn pack_indices(
    indices: &[u8],
    img_w: u32,
    img_h: u32,
    profile: &DisplayProfile,
    orientation: &str,
) -> Vec<u8> {
    let w = img_w as usize;
    let h = img_h as usize;

    let codes: Vec<u8> = if orientation == "portrait" && img_w == profile.height && img_h == profile.width {
        // Rotate 90 degrees CCW to match numpy.rot90(indices, k=1)
        let mut rotated = Vec::with_capacity(w * h);
        for new_y in 0..w {
            let old_x = w - 1 - new_y;
            for old_y in 0..h {
                let idx = indices[old_y * w + old_x] as usize;
                rotated.push(*profile.codes.get(idx).unwrap_or(&0));
            }
        }
        rotated
    } else {
        indices
            .iter()
            .map(|&idx| *profile.codes.get(idx as usize).unwrap_or(&0))
            .collect()
    };

    if profile.bpp == 1 {
        let mut out = Vec::with_capacity(codes.len().div_ceil(8));
        for chunk in codes.chunks(8) {
            let mut byte = 0u8;
            for (bit_idx, &c) in chunk.iter().enumerate() {
                if (c & 1) != 0 {
                    byte |= 1 << (7 - bit_idx);
                }
            }
            out.push(byte);
        }
        out
    } else {
        let mut out = Vec::with_capacity(codes.len() / 2);
        for pair in codes.chunks_exact(2) {
            out.push((pair[0] << 4) | (pair[1] & 0x0F));
        }
        out
    }
}
