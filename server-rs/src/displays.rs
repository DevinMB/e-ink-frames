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
    /// The panel scans its short side first, so portrait pictures go out as they are and
    /// landscape ones are turned. All other panels are the reverse.
    pub native_portrait: bool,
    /// Text size of the on-screen note, for panels with much smaller pixels than the rest.
    /// None picks a size from the picture height.
    pub note_scale: Option<u32>,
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
// Spectra 6 palette, validated by an on-glass A/B/C/D test on a real PhotoPainter
// panel (2026-12): these values beat a community "measured" palette, whose red and
// blue are far darker than this panel's actual inks and over-used red in skin tones.
const SPECTRA6_QUANT: &[[u8; 3]] = &[
    [20, 20, 20],
    [242, 240, 234],
    [238, 212, 32],
    [195, 42, 34],
    [34, 82, 178],
    [44, 134, 62],
];
const SPECTRA6_PREVIEW: &[[u8; 3]] = &[
    [28, 28, 30],
    [239, 236, 228],
    [232, 206, 52],
    [184, 52, 42],
    [44, 88, 166],
    [52, 126, 70],
];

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
        native_portrait: false,
        note_scale: None,
    },
    DisplayProfile {
        // Two controllers side by side, 1200 across and 1600 down. width/height stay in
        // landscape terms like every other profile. 11 px/mm against 5 on the 7.3".
        id: "spectra6_709",
        name: "7.09\" E Ink Spectra 6 (1600×1200)",
        short_name: "7.09\" Spectra 6",
        width: 1600,
        height: 1200,
        bpp: 4,
        codes: SPECTRA6_CODES,
        quant_palette: SPECTRA6_QUANT,
        preview_palette: SPECTRA6_PREVIEW,
        supports_color: true,
        native_portrait: true,
        note_scale: Some(4),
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
        native_portrait: false,
        note_scale: None,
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
        native_portrait: false,
        note_scale: None,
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
        native_portrait: false,
        note_scale: None,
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
        native_portrait: false,
        note_scale: None,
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
        native_portrait: false,
        note_scale: None,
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
/// See `pack_codes` for how pictures are turned into the panel's scan order.
pub fn pack_indices(
    indices: &[u8],
    img_w: u32,
    img_h: u32,
    profile: &DisplayProfile,
    orientation: &str,
) -> Vec<u8> {
    let codes: Vec<u8> = indices
        .iter()
        .map(|&idx| *profile.codes.get(idx as usize).unwrap_or(&0))
        .collect();
    pack_codes(codes, img_w, img_h, profile, orientation)
}

/// Pack raw panel codes (one per pixel, row-major) into the device .bin layout.
///
/// Landscape-native panels: portrait pictures are turned 90 degrees CCW.
/// Portrait-native panels: landscape pictures are turned 90 degrees CW, so the picture's
/// bottom edge lands on the panel's left side (the edge the case stands on sideways).
pub fn pack_codes(codes: Vec<u8>, img_w: u32, img_h: u32, profile: &DisplayProfile, orientation: &str) -> Vec<u8> {
    let w = img_w as usize;
    let h = img_h as usize;
    let is_portrait = orientation == "portrait" && img_w == profile.height && img_h == profile.width;
    let codes: Vec<u8> = match (profile.native_portrait, is_portrait) {
        (false, true) => {
            // Rotate 90 degrees CCW to match numpy.rot90(indices, k=1)
            let mut rotated = Vec::with_capacity(w * h);
            for new_y in 0..w {
                let old_x = w - 1 - new_y;
                for old_y in 0..h {
                    rotated.push(codes[old_y * w + old_x]);
                }
            }
            rotated
        }
        (true, false) => {
            let mut rotated = Vec::with_capacity(w * h);
            for old_x in 0..w {
                for old_y in (0..h).rev() {
                    rotated.push(codes[old_y * w + old_x]);
                }
            }
            rotated
        }
        _ => codes,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Panel code at (x, y) of a packed 1200x1600 file.
    fn at(bin: &[u8], x: usize, y: usize) -> u8 {
        let b = bin[(y * 1200 + x) / 2];
        if x % 2 == 0 { b >> 4 } else { b & 0x0F }
    }

    #[test]
    fn portrait_native_panel_scan_order() {
        let p = get_profile(Some("spectra6_709"));
        assert_eq!(p.id, "spectra6_709");

        // Portrait goes out untouched: top-left stays top-left.
        let mut codes = vec![1u8; 1200 * 1600];
        codes[0] = 3;
        codes[1199] = 5;
        let bin = pack_codes(codes, 1200, 1600, p, "portrait");
        assert_eq!(bin.len(), 960_000);
        assert_eq!((at(&bin, 0, 0), at(&bin, 1199, 0)), (3, 5));

        // Landscape: with the panel's left side down, the picture must read upright, so its
        // top-left is the panel's top-right and its bottom-left the panel's top-left.
        let mut codes = vec![1u8; 1600 * 1200];
        codes[0] = 3;
        codes[1199 * 1600] = 5;
        codes[1599] = 6;
        let bin = pack_codes(codes, 1600, 1200, p, "landscape");
        assert_eq!(bin.len(), 960_000);
        assert_eq!((at(&bin, 1199, 0), at(&bin, 0, 0), at(&bin, 1199, 1599)), (3, 5, 6));
    }
}
