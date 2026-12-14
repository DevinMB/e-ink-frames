//! Hardened e-ink image processing pipeline:
//! - Magic-byte format verification (rejects HTML/SVG/polyglots before decoding)
//! - Decompression-bomb dimension guard (rejects >40 MP before allocating pixel buffers)
//! - EXIF/metadata stripping (re-encodes clean RGB JPEG)
//! - Museum-placard bottom caption bar renderer (embedded crisp 5x7 pixel font, zero OS font deps)
//! - Fast Floyd-Steinberg error-diffusion dithering for any DisplayProfile (4bpp or 1bpp)

use flate2::write::GzEncoder;
use flate2::Compression;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{ColorType, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Rgb, RgbImage};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};

use crate::config::{MAX_IMAGE_DIM, MAX_IMAGE_PIXELS, MAX_UPLOAD_BYTES};
use crate::displays::{self, DisplayProfile};

pub struct ProcessedPhoto {
    pub original_jpeg: Vec<u8>,
    pub preview_png: Vec<u8>,
    pub eink_bin: Vec<u8>,
    pub eink_gz: Vec<u8>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug)]
pub struct ProcessOptions {
    pub orientation: String,
    pub rotate_deg: u16,     // 0, 90, 180, 270 clockwise
    pub fit_mode: String,    // "fill" | "contain" | "auto"
    pub matte_color: String, // "white" | "black"
    pub crop_x: f64,
    pub crop_y: f64,
    pub crop_w: f64,
    pub crop_h: f64,
    pub brightness: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub display_profile: String,
    pub note_text: String,
}

impl Default for ProcessOptions {
    fn default() -> Self {
        Self {
            orientation: "landscape".to_string(),
            rotate_deg: 0,
            fit_mode: "fill".to_string(),
            matte_color: "white".to_string(),
            crop_x: 0.0,
            crop_y: 0.0,
            crop_w: 1.0,
            crop_h: 1.0,
            brightness: 1.0,
            contrast: 1.08,
            saturation: 1.25,
            display_profile: "spectra6_73".to_string(),
            note_text: String::new(),
        }
    }
}

/// Strictly verify image magic bytes before handing untrusted bytes to any decoder.
fn detect_allowed_format(raw: &[u8]) -> Result<ImageFormat, String> {
    if raw.len() < 12 {
        return Err("File is too small to be a valid image".to_string());
    }
    // Reject obvious HTML/SVG/XML/script payloads immediately
    let head = &raw[..raw.len().min(64)];
    if head.starts_with(b"<") || head.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg")) {
        return Err("SVG and HTML files are not permitted".to_string());
    }
    // JPEG: FF D8 FF
    if raw[0] == 0xFF && raw[1] == 0xD8 && raw[2] == 0xFF {
        return Ok(ImageFormat::Jpeg);
    }
    // PNG: 89 50 4E 47 0D 0A 1A 0A
    if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Ok(ImageFormat::Png);
    }
    // WebP: RIFF....WEBP
    if &raw[0..4] == b"RIFF" && &raw[8..12] == b"WEBP" {
        return Ok(ImageFormat::WebP);
    }
    // GIF87a / GIF89a
    if raw.starts_with(b"GIF87a") || raw.starts_with(b"GIF89a") {
        return Ok(ImageFormat::Gif);
    }
    Err("Unsupported image format — upload JPG, PNG, WebP, or GIF".to_string())
}

pub fn process_photo_bytes(raw_bytes: &[u8], opts: &ProcessOptions) -> Result<ProcessedPhoto, String> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_UPLOAD_BYTES {
        return Err("Invalid or oversized image (max 15 MB)".to_string());
    }

    let fmt = detect_allowed_format(raw_bytes)?;

    // Decompression-bomb guard: inspect dimensions BEFORE decoding pixels
    let mut reader = ImageReader::new(Cursor::new(raw_bytes));
    reader.set_format(fmt);
    let (src_w, src_h) = reader
        .into_dimensions()
        .map_err(|_| "Corrupted or unreadable image header".to_string())?;
    if src_w == 0
        || src_h == 0
        || src_w > MAX_IMAGE_DIM
        || src_h > MAX_IMAGE_DIM
        || (src_w as u64) * (src_h as u64) > MAX_IMAGE_PIXELS
    {
        return Err("Image dimensions exceed safety limits (max 40 megapixels)".to_string());
    }

    let mut reader2 = ImageReader::new(Cursor::new(raw_bytes));
    reader2.set_format(fmt);
    let mut decoder = reader2
        .into_decoder()
        .map_err(|_| "Could not decode image header".to_string())?;
    let exif_orient = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut dyn_img = DynamicImage::from_decoder(decoder)
        .map_err(|_| "Could not decode image pixels".to_string())?;
    // Auto-apply camera/phone EXIF orientation so sideways phone photos import upright!
    dyn_img.apply_orientation(exif_orient);

    // Save clean EXIF-stripped, upright, UNCROPPED source JPEG (max 1600px) so users can
    // always re-crop, reposition, or rotate the photo later without losing edges.
    let source_for_save = if dyn_img.width() > 1600 || dyn_img.height() > 1600 {
        dyn_img.resize(1600, 1600, FilterType::Lanczos3).to_rgb8()
    } else {
        dyn_img.to_rgb8()
    };
    let mut original_jpeg = Vec::new();
    {
        let mut enc = JpegEncoder::new_with_quality(&mut original_jpeg, 90);
        enc.encode(
            source_for_save.as_raw(),
            source_for_save.width(),
            source_for_save.height(),
            ColorType::Rgb8.into(),
        )
        .map_err(|e| format!("JPEG encode error: {e}"))?;
    }

    // Apply user's explicit clockwise rotation (0, 90, 180, 270)
    let rotated = match opts.rotate_deg % 360 {
        90 => dyn_img.rotate90(),
        180 => dyn_img.rotate180(),
        270 => dyn_img.rotate270(),
        _ => dyn_img,
    };
    let rgb = rotated.to_rgb8();

    let profile = displays::get_profile(Some(&opts.display_profile));
    let is_portrait = opts.orientation == "portrait";
    let (target_w, target_h) = if is_portrait {
        (profile.height, profile.width)
    } else {
        (profile.width, profile.height)
    };

    let use_contain = match opts.fit_mode.as_str() {
        "contain" => true,
        "auto" => {
            let src_is_portrait = rgb.height() > rgb.width();
            src_is_portrait != is_portrait
        }
        _ => false,
    };

    let fitted = if use_contain {
        fit_with_matte(
            &rgb,
            target_w,
            target_h,
            &opts.matte_color,
            opts.crop_x,
            opts.crop_y,
            opts.crop_w,
            opts.crop_h,
        )
    } else {
        crop_and_resize(
            &rgb,
            target_w,
            target_h,
            opts.crop_x,
            opts.crop_y,
            opts.crop_w,
            opts.crop_h,
        )
    };

    let mut tuned = apply_enhancements(
        &fitted,
        opts.brightness.clamp(0.5, 1.8) as f32,
        opts.contrast.clamp(0.5, 2.0) as f32,
        if profile.supports_color {
            opts.saturation.clamp(0.0, 2.2) as f32
        } else {
            0.0
        },
    );

    if !opts.note_text.trim().is_empty() {
        render_note_placard(&mut tuned, &opts.note_text);
    }

    let (indices, preview_img) = dither_for_profile(&tuned, profile);

    let mut preview_png = Vec::new();
    {
        let enc = PngEncoder::new(&mut preview_png);
        enc.write_image(
            preview_img.as_raw(),
            preview_img.width(),
            preview_img.height(),
            ColorType::Rgb8.into(),
        )
        .map_err(|e| format!("PNG encode error: {e}"))?;
    }

    let eink_bin = displays::pack_indices(
        &indices,
        target_w,
        target_h,
        profile,
        if is_portrait { "portrait" } else { "landscape" },
    );

    let mut gz_enc = GzEncoder::new(Vec::new(), Compression::best());
    gz_enc
        .write_all(&eink_bin)
        .map_err(|e| format!("Gzip error: {e}"))?;
    let eink_gz = gz_enc.finish().map_err(|e| format!("Gzip finish: {e}"))?;

    let sha256 = hex::encode(Sha256::digest(&eink_bin));

    Ok(ProcessedPhoto {
        original_jpeg,
        preview_png,
        eink_bin,
        eink_gz,
        sha256,
        width: target_w,
        height: target_h,
    })
}

fn crop_and_resize(
    img: &RgbImage,
    target_w: u32,
    target_h: u32,
    crop_x: f64,
    crop_y: f64,
    crop_w: f64,
    crop_h: f64,
) -> RgbImage {
    let iw = img.width() as f64;
    let ih = img.height() as f64;

    let cx = crop_x.clamp(0.0, 0.99);
    let cy = crop_y.clamp(0.0, 0.99);
    let cw = crop_w.clamp(0.02, 1.0 - cx);
    let ch = crop_h.clamp(0.02, 1.0 - cy);

    let left = (cx * iw).round() as u32;
    let top = (cy * ih).round() as u32;
    let right = ((cx + cw) * iw).round().clamp((left + 1) as f64, iw) as u32;
    let bottom = ((cy + ch) * ih).round().clamp((top + 1) as f64, ih) as u32;

    let cropped = image::imageops::crop_imm(img, left, top, right - left, bottom - top).to_image();

    // Aspect-fill (cover) center crop before Lanczos3 resize
    let target_ratio = target_w as f64 / target_h as f64;
    let src_ratio = cropped.width() as f64 / cropped.height() as f64;
    let cover = if (src_ratio - target_ratio).abs() > 0.002 {
        if src_ratio > target_ratio {
            let new_w = ((cropped.height() as f64) * target_ratio).round().max(1.0) as u32;
            let x0 = (cropped.width().saturating_sub(new_w)) / 2;
            image::imageops::crop_imm(&cropped, x0, 0, new_w.min(cropped.width()), cropped.height())
                .to_image()
        } else {
            let new_h = ((cropped.width() as f64) / target_ratio).round().max(1.0) as u32;
            let y0 = (cropped.height().saturating_sub(new_h)) / 2;
            image::imageops::crop_imm(&cropped, 0, y0, cropped.width(), new_h.min(cropped.height()))
                .to_image()
        }
    } else {
        cropped
    };

    image::imageops::resize(&cover, target_w, target_h, FilterType::Lanczos3)
}

#[allow(clippy::too_many_arguments)]
fn fit_with_matte(
    img: &RgbImage,
    target_w: u32,
    target_h: u32,
    matte_color: &str,
    crop_x: f64,
    crop_y: f64,
    crop_w: f64,
    crop_h: f64,
) -> RgbImage {
    let iw = img.width() as f64;
    let ih = img.height() as f64;
    let cx = crop_x.clamp(0.0, 0.99);
    let cy = crop_y.clamp(0.0, 0.99);
    let cw = crop_w.clamp(0.02, 1.0 - cx);
    let ch = crop_h.clamp(0.02, 1.0 - cy);

    let left = (cx * iw).round() as u32;
    let top = (cy * ih).round() as u32;
    let right = ((cx + cw) * iw).round().clamp((left + 1) as f64, iw) as u32;
    let bottom = ((cy + ch) * ih).round().clamp((top + 1) as f64, ih) as u32;
    let sub = image::imageops::crop_imm(img, left, top, right - left, bottom - top).to_image();

    let bg = if matte_color == "black" {
        Rgb([20, 20, 20])
    } else {
        Rgb([242, 240, 234]) // Spectra 6 archival warm paper white
    };
    let mut canvas = RgbImage::from_pixel(target_w, target_h, bg);

    // Scale proportionally to fit cleanly inside target_w x target_h
    let scale = (target_w as f64 / sub.width() as f64).min(target_h as f64 / sub.height() as f64);
    let new_w = ((sub.width() as f64) * scale).round().clamp(1.0, target_w as f64) as u32;
    let new_h = ((sub.height() as f64) * scale).round().clamp(1.0, target_h as f64) as u32;
    let resized = image::imageops::resize(&sub, new_w, new_h, FilterType::Lanczos3);

    let off_x = (target_w - new_w) / 2;
    let off_y = (target_h - new_h) / 2;
    image::imageops::overlay(&mut canvas, &resized, off_x as i64, off_y as i64);
    canvas
}

fn apply_enhancements(img: &RgbImage, brightness: f32, contrast: f32, saturation: f32) -> RgbImage {
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let mut r = p[0] as f32 * brightness;
        let mut g = p[1] as f32 * brightness;
        let mut b = p[2] as f32 * brightness;

        // Contrast around 128
        r = (r - 128.0) * contrast + 128.0;
        g = (g - 128.0) * contrast + 128.0;
        b = (b - 128.0) * contrast + 128.0;

        // Saturation around Rec.709 luminance
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = luma + (r - luma) * saturation;
        g = luma + (g - luma) * saturation;
        b = luma + (b - luma) * saturation;

        p[0] = r.clamp(0.0, 255.0) as u8;
        p[1] = g.clamp(0.0, 255.0) as u8;
        p[2] = b.clamp(0.0, 255.0) as u8;
    }
    out
}

fn dither_for_profile(img: &RgbImage, profile: &DisplayProfile) -> (Vec<u8>, RgbImage) {
    let w = img.width() as usize;
    let h = img.height() as usize;
    let mut buf = vec![0.0f32; w * h * 3];
    for (i, p) in img.pixels().enumerate() {
        buf[i * 3] = p[0] as f32;
        buf[i * 3 + 1] = p[1] as f32;
        buf[i * 3 + 2] = p[2] as f32;
    }

    let mut indices = vec![0u8; w * h];
    let mut preview = RgbImage::new(img.width(), img.height());
    let quant = profile.quant_palette;
    let prev = profile.preview_palette;

    for y in 0..h {
        for x in 0..w {
            let idx = (y * w + x) * 3;
            let r0 = buf[idx];
            let g0 = buf[idx + 1];
            let b0 = buf[idx + 2];

            let mut best = 0usize;
            let mut best_dist = f32::MAX;
            for (p_idx, pal) in quant.iter().enumerate() {
                let dr = r0 - pal[0] as f32;
                let dg = g0 - pal[1] as f32;
                let db = b0 - pal[2] as f32;
                let dist = dr * dr * 2.5 + dg * dg * 4.0 + db * db * 2.0;
                if dist < best_dist {
                    best_dist = dist;
                    best = p_idx;
                }
            }

            indices[y * w + x] = best as u8;
            let pp = prev[best];
            preview.put_pixel(x as u32, y as u32, Rgb([pp[0], pp[1], pp[2]]));

            let er = r0 - quant[best][0] as f32;
            let eg = g0 - quant[best][1] as f32;
            let eb = b0 - quant[best][2] as f32;

            let mut diffuse = |nx: isize, ny: isize, weight: f32| {
                if nx < 0 || nx >= w as isize || ny >= h as isize {
                    return;
                }
                let ni = (ny as usize * w + nx as usize) * 3;
                buf[ni] = (buf[ni] + er * weight).clamp(0.0, 255.0);
                buf[ni + 1] = (buf[ni + 1] + eg * weight).clamp(0.0, 255.0);
                buf[ni + 2] = (buf[ni + 2] + eb * weight).clamp(0.0, 255.0);
            };

            let xi = x as isize;
            let yi = y as isize;
            diffuse(xi + 1, yi, 7.0 / 16.0);
            diffuse(xi - 1, yi + 1, 3.0 / 16.0);
            diffuse(xi, yi + 1, 5.0 / 16.0);
            diffuse(xi + 1, yi + 1, 1.0 / 16.0);
        }
    }

    (indices, preview)
}

/// Render a clean museum-placard caption bar along the bottom edge using a built-in crisp 5x7 bitmap font.
pub fn render_note_placard(img: &mut RgbImage, note_text: &str) {
    let clean: String = note_text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else if c == '—' || c == '–' { '-' } else { ' ' })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return;
    }

    let w = img.width();
    let h = img.height();
    let scale = if h >= 900 { 3u32 } else { 2u32 };
    let bar_h = (h / 10).clamp(36, 76);
    let y0 = h.saturating_sub(bar_h);

    let bg = Rgb([244, 241, 234]);
    let border = Rgb([28, 28, 30]);
    let fg = Rgb([24, 24, 26]);

    for y in y0..h {
        let color = if y < y0 + 2 { border } else { bg };
        for x in 0..w {
            img.put_pixel(x, y, color);
        }
    }

    let char_adv = 6 * scale;
    let max_chars = ((w.saturating_sub(28)) / char_adv).max(4) as usize;
    let mut display: String = clean.chars().take(max_chars).collect();
    if clean.chars().count() > max_chars && max_chars > 3 {
        display = format!("{}...", clean.chars().take(max_chars - 3).collect::<String>().trim_end());
    }

    let text_w = (display.len() as u32) * char_adv;
    let text_h = 7 * scale;
    let start_x = w.saturating_sub(text_w) / 2;
    let start_y = y0 + 2 + bar_h.saturating_sub(2 + text_h) / 2;

    for (idx, ch) in display.chars().enumerate() {
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        let gx = start_x + (idx as u32) * char_adv;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if (bits >> (4 - col)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = gx + col * scale + sx;
                            let py = start_y + (row as u32) * scale + sy;
                            if px < w && py < h {
                                img.put_pixel(px, py, fg);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn glyph_5x7(c: char) -> [u8; 7] {
    match c {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0E, 0x11, 0x10, 0x0E, 0x01, 0x11, 0x0E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '?' => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x00; 7],
    }
}
