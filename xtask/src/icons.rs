//! `cargo xtask make-icons`: draws FMX's app icon (the blue clapperboard tile
//! from the app) in every size the installers need and writes packaging/icons/:
//! fmx.png (512 px), fmx-<n>.png, fmx.ico (Windows) and fmx.icns (macOS).

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::imageops::{FilterType, resize};
use image::{ExtendedColorType, Rgba, RgbaImage};
use std::fs;
use std::io::Cursor;

const FILM_SLATE: char = '\u{E8C2}'; // art::glyph::FILM_SLATE, the app's logo glyph
const BLUE: [u8; 3] = [59, 130, 246]; // art::hue::BLUE
const PNG_SIZES: [u32; 8] = [16, 24, 32, 48, 64, 128, 256, 512];
const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
/// Highlight alpha over the top half, like the in-app solid tiles.
const HIGHLIGHT: u32 = 22;

/// True when (x, y) lies inside the rounded square.
fn inside(x: f32, y: f32, lo: f32, hi: f32, radius: f32) -> bool {
    if x < lo || x >= hi || y < lo || y >= hi {
        return false;
    }
    let cx = x.clamp(lo + radius, hi - radius);
    let cy = y.clamp(lo + radius, hi - radius);
    let (dx, dy) = (x - cx, y - cy);
    dx * dx + dy * dy <= radius * radius
}

fn blend(dst: &mut Rgba<u8>, src: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    for (d, s) in dst.0.iter_mut().zip(src) {
        *d = (f32::from(*d) * (1.0 - a) + f32::from(s) * a).round() as u8;
    }
}

/// The logo tile at 4x, scaled down for clean edges.
fn draw(size: u32, font: &FontRef) -> RgbaImage {
    let big = size * 4;
    let mut img = RgbaImage::new(big, big);
    let pad = (big as f32 * 0.06).round();
    let (lo, hi) = (pad, big as f32 - pad);
    let radius = ((hi - lo) * 0.24).round();
    for y in 0..big {
        for x in 0..big {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if inside(fx, fy, lo, hi, radius) {
                let mut c = [BLUE[0], BLUE[1], BLUE[2]];
                if y <= big / 2 {
                    for v in &mut c {
                        let up = 255 - u32::from(*v);
                        *v += (up * HIGHLIGHT / 255) as u8;
                    }
                }
                img.put_pixel(x, y, Rgba([c[0], c[1], c[2], 255]));
            }
        }
    }
    let em = (hi - lo) * 0.58;
    // `PxScale` is the ascent-to-descent height; a text size is the em square.
    let scale = PxScale::from(em * font.height_unscaled() / font.units_per_em().unwrap_or(1000.0));
    let scaled = font.as_scaled(scale);
    let glyph = scaled.scaled_glyph(FILM_SLATE);
    // Like a middle-middle text anchor: centred on the advance width and on
    // the line box between ascender and descender.
    let at = point(
        big as f32 / 2.0 - scaled.h_advance(glyph.id) / 2.0,
        big as f32 / 2.0 + (scaled.ascent() + scaled.descent()) / 2.0,
    );
    let glyph = ab_glyph::Glyph {
        position: at,
        ..glyph
    };
    if let Some(placed) = font.outline_glyph(glyph) {
        let pb = placed.px_bounds();
        placed.draw(|gx, gy, coverage| {
            let (x, y) = (
                pb.min.x as i64 + i64::from(gx),
                pb.min.y as i64 + i64::from(gy),
            );
            if (0..i64::from(big)).contains(&x) && (0..i64::from(big)).contains(&y) {
                blend(
                    img.get_pixel_mut(x as u32, y as u32),
                    [255, 255, 255],
                    coverage,
                );
            }
        });
    }
    resize(&img, size, size, FilterType::Lanczos3)
}

fn png_bytes(img: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn ico_bytes(font: &FontRef) -> Result<Vec<u8>, String> {
    let frames: Vec<IcoFrame> = ICO_SIZES
        .iter()
        .map(|&n| {
            let img = draw(n, font);
            IcoFrame::as_png(img.as_raw(), n, n, ExtendedColorType::Rgba8)
                .map_err(|e| e.to_string())
        })
        .collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    IcoEncoder::new(&mut out)
        .encode_images(&frames)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// A macOS icon: PNG payloads in the standard `icp4`..`ic10` slots.
fn icns_bytes(font: &FontRef) -> Result<Vec<u8>, String> {
    let slots: [(&[u8; 4], u32); 6] = [
        (b"icp4", 16),
        (b"icp5", 32),
        (b"ic07", 128),
        (b"ic08", 256),
        (b"ic09", 512),
        (b"ic10", 1024),
    ];
    let mut body = Vec::new();
    for (tag, size) in slots {
        let png = png_bytes(&draw(size, font))?;
        body.extend_from_slice(tag);
        body.extend_from_slice(
            &u32::try_from(png.len() + 8)
                .map_err(|e| e.to_string())?
                .to_be_bytes(),
        );
        body.extend_from_slice(&png);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(
        &u32::try_from(body.len() + 8)
            .map_err(|e| e.to_string())?
            .to_be_bytes(),
    );
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn run() -> Result<u8, String> {
    let root = crate::repo_root();
    let font_data =
        fs::read(root.join("assets/fonts/Phosphor-Fill.ttf")).map_err(|e| e.to_string())?;
    let font = FontRef::try_from_slice(&font_data).map_err(|e| e.to_string())?;
    let out = root.join("packaging/icons");
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    for n in PNG_SIZES {
        fs::write(
            out.join(format!("fmx-{n}.png")),
            png_bytes(&draw(n, &font))?,
        )
        .map_err(|e| e.to_string())?;
    }
    fs::write(out.join("fmx.png"), png_bytes(&draw(512, &font))?).map_err(|e| e.to_string())?;
    fs::write(out.join("fmx.ico"), ico_bytes(&font)?).map_err(|e| e.to_string())?;
    fs::write(out.join("fmx.icns"), icns_bytes(&font)?).map_err(|e| e.to_string())?;
    println!("icons written to {}", out.display());
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn font() -> Vec<u8> {
        fs::read(crate::repo_root().join("assets/fonts/Phosphor-Fill.ttf")).expect("font")
    }

    #[test]
    fn tile_is_blue_with_transparent_corners_and_a_white_glyph() {
        let data = font();
        let font = FontRef::try_from_slice(&data).expect("font");
        let img = draw(128, &font);
        assert_eq!(img.get_pixel(0, 0).0[3], 0, "corner is transparent");
        let edge = img.get_pixel(64, 12).0;
        assert_eq!(edge[3], 255);
        assert!(edge[2] > edge[0], "tile is blue");
        let white = img
            .pixels()
            .filter(|p| p.0[0] > 240 && p.0[1] > 240 && p.0[2] > 240)
            .count();
        assert!(white > 200, "glyph is drawn ({white} white pixels)");
    }

    #[test]
    fn containers_have_valid_headers() {
        let data = font();
        let font = FontRef::try_from_slice(&data).expect("font");
        let ico = ico_bytes(&font).expect("ico");
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 7);
        let icns = icns_bytes(&font).expect("icns");
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes([icns[4], icns[5], icns[6], icns[7]]) as usize,
            icns.len()
        );
    }
}
