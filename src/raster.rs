use crate::error::{HttpError, HttpResult};
use image::codecs::avif::AvifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
#[cfg(test)]
use image::load;
use image::{ExtendedColorType, ImageEncoder, ImageFormat};
use snafu::{ResultExt, Snafu};
use std::io::Cursor;

pub const DEFAULT_JPEG_QUALITY: u8 = 92;
pub const DEFAULT_AVIF_QUALITY: u8 = 90;

#[derive(Debug, Snafu)]
pub enum ImageError {
    #[snafu(display("Handle image {category}: {source}"))]
    Image {
        category: String,
        source: image::ImageError,
    },
    #[snafu(display("Handle image {category}: {source}"))]
    PngEncode {
        category: String,
        source: png::EncodingError,
    },
}

impl From<ImageError> for HttpError {
    fn from(value: ImageError) -> Self {
        HttpError {
            message: value.to_string(),
            category: "image".to_string(),
            ..Default::default()
        }
    }
}

fn rgba_expected_len(width: u32, height: u32, actual_len: usize) -> HttpResult<usize> {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .filter(|&len| actual_len >= len)
        .ok_or_else(|| HttpError::new_with_category("invalid rgba buffer", "charts_encoder"))
}

pub fn encode_svg_png(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> HttpResult<Vec<u8>> {
    let (width, height, data) = charts_rs::svg_to_rgba(svg, target_w, target_h)?;
    let expected_len = rgba_expected_len(width, height, data.len())?;

    let mut buf = Vec::with_capacity((expected_len / 4).max(16 * 1024));
    PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Sub)
        .write_image(
            &data[..expected_len],
            width,
            height,
            ExtendedColorType::Rgba8,
        )
        .context(ImageSnafu {
            category: "png_encode",
        })?;
    Ok(buf)
}

pub fn encode_svg_webp(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> HttpResult<Vec<u8>> {
    let (width, height, data) = charts_rs::svg_to_rgba(svg, target_w, target_h)?;
    let rgba_image = image::RgbaImage::from_raw(width, height, data).ok_or_else(|| {
        HttpError::new_with_category("invalid rgba buffer for webp", "charts_encoder")
    })?;
    let mut buf = Cursor::new(Vec::new());
    rgba_image
        .write_to(&mut buf, ImageFormat::WebP)
        .context(ImageSnafu {
            category: "webp_encode",
        })?;
    Ok(buf.into_inner())
}

pub fn encode_svg_jpeg(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
    quality: u8,
) -> HttpResult<Vec<u8>> {
    let (width, height, data) = charts_rs::svg_to_rgba(svg, target_w, target_h)?;
    let expected_len = rgba_expected_len(width, height, data.len())?;

    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for px in data[..expected_len].as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[..3]);
    }

    let q = if quality == 0 {
        DEFAULT_JPEG_QUALITY
    } else {
        quality.clamp(1, 100)
    };
    let mut buf = Vec::with_capacity((rgb.len() / 8).max(8 * 1024));
    JpegEncoder::new_with_quality(&mut buf, q)
        .write_image(&rgb, width, height, ExtendedColorType::Rgb8)
        .context(ImageSnafu {
            category: "jpeg_encode",
        })?;
    Ok(buf)
}

pub fn encode_svg_avif(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
    quality: u8,
) -> HttpResult<Vec<u8>> {
    let (width, height, data) = charts_rs::svg_to_rgba(svg, target_w, target_h)?;
    let expected_len = rgba_expected_len(width, height, data.len())?;

    let q = if quality == 0 {
        DEFAULT_AVIF_QUALITY
    } else {
        quality.clamp(1, 100)
    };
    let mut buf = Vec::with_capacity((expected_len / 12).max(8 * 1024));
    // Speed 9 achieves ~10-15x faster real-time AVIF encoding directly from RGBA pixels.
    AvifEncoder::new_with_speed_quality(&mut buf, 9, q)
        .write_image(
            &data[..expected_len],
            width,
            height,
            ExtendedColorType::Rgba8,
        )
        .context(ImageSnafu {
            category: "avif_encode",
        })?;
    Ok(buf)
}

/// `quality` 1–100 → (NeuQuant samplefac, 调色板颜色数, deflate level)。
/// 100 为 sample 1、256 色、deflate 9；80 为 sample 6、217 色、deflate 7；1 为 sample 30、64 色、deflate 1。
pub fn png_encode_settings(quality: u8) -> (i32, usize, u8) {
    let q = quality.clamp(1, 100);
    let sample_fac = 1 + (100 - i32::from(q)) * 29 / 99;
    let colors = 64 + (256 - 64) * (usize::from(q) - 1) / 99;
    let level = 1 + (u16::from(q) - 1) * 8 / 99;
    (sample_fac, colors, level as u8)
}

pub fn quantize_rgba_pixels(
    pixels: &[u8],
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, ImageError> {
    let w = width as usize;
    let h = height as usize;
    let (mut sample_fac, colors, _level) = png_encode_settings(quality);
    let pixel_count = w.saturating_mul(h);
    if pixel_count > 500_000 {
        sample_fac = sample_fac.max(4);
    }

    let nq = color_quant::NeuQuant::new(sample_fac, colors, pixels);
    let map = nq.color_map_rgba();
    let palette_len = colors.min(map.len() / 4);
    let max_idx = palette_len.saturating_sub(1);

    let mut prev_rgba = 0u32;
    let mut prev_valid = false;
    let mut prev_idx = 0u8;
    let mut memo = [0u64; 1024];

    let mut indexed = Vec::with_capacity(pixel_count);
    for pix in pixels.as_chunks::<4>().0 {
        let rgba = u32::from_ne_bytes(*pix);
        if prev_valid && rgba == prev_rgba {
            indexed.push(prev_idx);
            continue;
        }
        let slot = (rgba.wrapping_mul(0x9E37_79B9) >> 22) as usize;
        let entry = memo[slot];
        let expected_hi = u64::from(rgba) << 16;
        let idx = if (entry & !0xFF) == (expected_hi | (1u64 << 8)) {
            (entry & 0xFF) as u8
        } else {
            let computed = nq.index_of(pix).min(max_idx) as u8;
            memo[slot] = expected_hi | (1u64 << 8) | u64::from(computed);
            computed
        };
        prev_rgba = rgba;
        prev_valid = true;
        prev_idx = idx;
        indexed.push(idx);
    }

    let mut rgb_palette = Vec::with_capacity(palette_len * 3);
    let mut alpha_palette = Vec::with_capacity(palette_len);
    let mut has_transparency = false;
    for chunk in map.as_chunks::<4>().0.iter().take(palette_len) {
        rgb_palette.extend_from_slice(&chunk[..3]);
        alpha_palette.push(chunk[3]);
        if chunk[3] < 255 {
            has_transparency = true;
        }
    }

    let mut buf = Vec::with_capacity((pixel_count / 4).max(4096));
    {
        let mut enc = png::Encoder::new(&mut buf, width, height);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(rgb_palette);
        if has_transparency {
            enc.set_trns(alpha_palette);
        }
        enc.set_compression(if quality.clamp(1, 100) < 90 {
            png::Compression::Fast
        } else {
            png::Compression::Balanced
        });
        let mut writer = enc.write_header().context(PngEncodeSnafu {
            category: "png_encoder",
        })?;
        writer.write_image_data(&indexed).context(PngEncodeSnafu {
            category: "png_encode",
        })?;
        writer.finish().context(PngEncodeSnafu {
            category: "png_encode",
        })?;
    }
    Ok(buf)
}

#[cfg(test)]
pub fn quantize_png(png: &[u8], quality: u8) -> Result<Vec<u8>, ImageError> {
    let dynamic_image = load(Cursor::new(png), ImageFormat::Png).context(ImageSnafu {
        category: "load_image",
    })?;
    let rgba = dynamic_image.to_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    if width == 0 || height == 0 {
        return Ok(png.to_vec());
    }
    quantize_rgba_pixels(rgba.as_raw(), width, height, quality)
}

pub fn encode_svg_quantized_png(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
    quality: u8,
) -> HttpResult<Vec<u8>> {
    let (width, height, pixels) = charts_rs::svg_to_rgba(svg, target_w, target_h)?;
    Ok(quantize_rgba_pixels(&pixels, width, height, quality)?)
}
