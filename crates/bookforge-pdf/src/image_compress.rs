//! Pure-Rust compression of large extracted PNG figures into JPEG for EPUB.
//!
//! Small graphics, transparent assets, and flat diagrams that stay smaller as
//! PNG are left untouched.

use std::io::Cursor;

use image::{
    DynamicImage, GenericImageView, ImageFormat, codecs::jpeg::JpegEncoder, imageops::FilterType,
};

use crate::model::{DocBlock, ImageAsset};

pub const MIN_PNG_BYTES_TO_COMPRESS: usize = 48 * 1024;
pub const MAX_FIGURE_EDGE_PX: u32 = 1400;
pub const FIGURE_JPEG_QUALITY: u8 = 82;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CompressionStats {
    pub converted: usize,
    pub bytes_saved: usize,
}

/// Compress eligible large opaque PNG figures inside `blocks` into JPEG.
/// Layout metadata (`image.width` / `image.height` PDF coordinates) is kept intact.
pub fn compress_large_png_figures(blocks: &mut [DocBlock]) -> CompressionStats {
    let mut stats = CompressionStats::default();
    for block in blocks {
        let DocBlock::Figure { image, .. } = block else {
            continue;
        };
        if let Some(saved) = compress_asset_if_smaller(image) {
            stats.converted += 1;
            stats.bytes_saved += saved;
        }
    }
    stats
}

fn compress_asset_if_smaller(asset: &mut ImageAsset) -> Option<usize> {
    if asset.media_type != "image/png" || asset.bytes.len() < MIN_PNG_BYTES_TO_COMPRESS {
        return None;
    }
    let decoded = image::load_from_memory_with_format(&asset.bytes, ImageFormat::Png).ok()?;
    if has_non_opaque_alpha(&decoded) || looks_like_line_art(&decoded) {
        return None;
    }
    let (w, h) = decoded.dimensions();
    let prepared = if w > MAX_FIGURE_EDGE_PX || h > MAX_FIGURE_EDGE_PX {
        decoded.resize(MAX_FIGURE_EDGE_PX, MAX_FIGURE_EDGE_PX, FilterType::Lanczos3)
    } else {
        decoded
    };
    let rgb = prepared.to_rgb8();
    let mut jpeg_bytes = Vec::with_capacity(asset.bytes.len() / 2);
    let mut encoder =
        JpegEncoder::new_with_quality(Cursor::new(&mut jpeg_bytes), FIGURE_JPEG_QUALITY);
    encoder.encode_image(&rgb).ok()?;

    // Keep JPEG only when it provides a meaningful size reduction (>= ~10%).
    let threshold = asset.bytes.len().saturating_sub(asset.bytes.len() / 10);
    if jpeg_bytes.is_empty() || jpeg_bytes.len() > threshold {
        return None;
    }
    let saved = asset.bytes.len() - jpeg_bytes.len();
    asset.bytes = jpeg_bytes;
    asset.media_type = "image/jpeg".to_string();
    if let Some(stem) = asset.href.strip_suffix(".png") {
        asset.href = format!("{stem}.jpg");
    }
    Some(saved)
}

fn has_non_opaque_alpha(image: &DynamicImage) -> bool {
    if !image.color().has_alpha() {
        return false;
    }
    let rgba = image.to_rgba8();
    rgba.pixels().any(|px| px[3] < u8::MAX)
}

/// F53: line-art, charts and diagrams lose their thin strokes and flat
/// fills in JPEG. Keep them as PNG when the palette is limited or when the
/// image is mostly flat background crossed by crisp edges. Only continuous
/// tone photographs take the JPEG path.
fn looks_like_line_art(image: &DynamicImage) -> bool {
    const MAX_SAMPLED_COLORS: usize = 64;
    let rgb = image.to_rgb8();
    let (w, h) = rgb.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    let total = (w as usize).saturating_mul(h as usize);
    let step = (total / 32_768).max(1);
    let mut palette = std::collections::HashSet::new();
    for (idx, px) in rgb.pixels().enumerate() {
        if idx % step != 0 {
            continue;
        }
        palette.insert(px.0);
        if palette.len() > MAX_SAMPLED_COLORS {
            break;
        }
    }
    if palette.len() <= MAX_SAMPLED_COLORS {
        return true;
    }
    let mut pairs = 0usize;
    let mut flat = 0usize;
    let mut edges = 0usize;
    let sample_stride = (((total as f64 / 65_536.0).sqrt().ceil() as usize).max(1)).max(1) as u32;
    for y in (0..h).step_by(sample_stride as usize) {
        for x in (0..w.saturating_sub(1)).step_by(sample_stride as usize) {
            let a = rgb.get_pixel(x, y).0;
            let b = rgb.get_pixel(x + 1, y).0;
            pairs += 1;
            let diff = (a[0] as i32 - b[0] as i32)
                .abs()
                .max((a[1] as i32 - b[1] as i32).abs())
                .max((a[2] as i32 - b[2] as i32).abs());
            if diff <= 4 {
                flat += 1;
            } else if diff >= 48 {
                edges += 1;
            }
        }
    }
    pairs > 0 && flat * 100 >= pairs * 55 && edges * 100 >= pairs * 5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png(rgba: image::RgbaImage) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .expect("encode png");
        out
    }

    fn make_asset(bytes: Vec<u8>) -> ImageAsset {
        ImageAsset {
            id: "fig-1".to_string(),
            href: "images/pdf-image-0001.png".to_string(),
            media_type: "image/png".to_string(),
            bytes,
            page: 1,
            top: Some(0),
            left: Some(0),
            width: Some(400),
            height: Some(300),
        }
    }

    #[test]
    fn compresses_and_downscales_large_opaque_photo_png() {
        let (w, h) = (1800_u32, 1200_u32);
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            let n = x
                .wrapping_mul(2_654_435_761)
                .wrapping_add(y.wrapping_mul(2_246_822_519));
            let r = ((x * 255) / w) as u8 ^ ((n >> 16) as u8 & 0x1f);
            let g = ((y * 255) / h) as u8 ^ ((n >> 8) as u8 & 0x1f);
            let b = (((x + y) * 127) / (w + h)) as u8 ^ (n as u8 & 0x1f);
            image::Rgba([r, g, b, 255])
        });
        let png = encode_png(img);
        assert!(png.len() > MIN_PNG_BYTES_TO_COMPRESS);
        let orig_len = png.len();
        let mut blocks = vec![DocBlock::Figure {
            image: make_asset(png),
            caption: None,
        }];
        let stats = compress_large_png_figures(&mut blocks);
        assert_eq!(stats.converted, 1);
        assert!(
            stats.bytes_saved > orig_len / 2,
            "expected >50% saving: {stats:?}"
        );
        let DocBlock::Figure { image, .. } = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(image.media_type, "image/jpeg");
        assert_eq!(image.href, "images/pdf-image-0001.jpg");
        assert_eq!((image.width, image.height), (Some(400), Some(300)));
        let decoded = image::load_from_memory_with_format(&image.bytes, ImageFormat::Jpeg)
            .expect("valid jpeg");
        assert!(decoded.width() <= MAX_FIGURE_EDGE_PX);
        assert!(decoded.height() <= MAX_FIGURE_EDGE_PX);
    }

    #[test]
    fn f53_line_art_and_limited_palette_diagrams_stay_png() {
        let diagram = DynamicImage::ImageRgb8(image::RgbImage::from_fn(400, 300, |x, y| {
            if x % 20 == 0 || y % 20 == 0 {
                image::Rgb([0, 0, 0])
            } else {
                image::Rgb([255, 255, 255])
            }
        }));
        assert!(looks_like_line_art(&diagram));

        let (w, h) = (1200_u32, 900_u32);
        let mut limited = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let n = x.wrapping_mul(1_103_515_245) ^ y.wrapping_mul(12_345) ^ (x >> 3);
                let pick = (n % 12) as u8;
                limited.extend_from_slice(&[
                    pick.wrapping_mul(17),
                    pick.wrapping_add(3).wrapping_mul(19),
                    pick.wrapping_add(7).wrapping_mul(13),
                ]);
            }
        }
        let rgb = image::RgbImage::from_raw(w, h, limited).expect("rgb");
        let png = encode_png(DynamicImage::ImageRgb8(rgb).to_rgba8());
        assert!(png.len() > MIN_PNG_BYTES_TO_COMPRESS);
        let mut blocks = vec![DocBlock::Figure {
            image: make_asset(png),
            caption: None,
        }];
        assert_eq!(compress_large_png_figures(&mut blocks).converted, 0);
        let DocBlock::Figure { image, .. } = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(image.media_type, "image/png");
    }

    #[test]
    fn skips_small_and_transparent_pngs() {
        let small = encode_png(image::RgbaImage::from_pixel(
            32,
            32,
            image::Rgba([10, 20, 30, 255]),
        ));
        let mut blocks = vec![DocBlock::Figure {
            image: make_asset(small),
            caption: None,
        }];
        assert_eq!(compress_large_png_figures(&mut blocks).converted, 0);

        let transparent = image::RgbaImage::from_fn(900, 600, |x, y| {
            let n = x.wrapping_mul(31).wrapping_add(y.wrapping_mul(17));
            let a = if x < 50 { 128 } else { 255 };
            image::Rgba([
                (n % 255) as u8,
                ((n >> 3) % 255) as u8,
                ((n >> 5) % 255) as u8,
                a,
            ])
        });
        let png = encode_png(transparent);
        assert!(png.len() > MIN_PNG_BYTES_TO_COMPRESS);
        let mut blocks = vec![DocBlock::Figure {
            image: make_asset(png),
            caption: None,
        }];
        assert_eq!(compress_large_png_figures(&mut blocks).converted, 0);
        let DocBlock::Figure { image, .. } = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(image.media_type, "image/png");
        assert_eq!(image.href, "images/pdf-image-0001.png");
    }
}
