use crate::cache;
use crate::error::{HttpError, HttpResult};
use image::codecs::avif::AvifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
#[cfg(test)]
use image::load;
use image::{ExtendedColorType, ImageEncoder, ImageFormat};
use parking_lot::{Mutex, RwLock};
use resvg::tiny_skia;
use resvg::usvg::{self, fontdb};
use snafu::{ResultExt, Snafu};
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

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

static CUSTOM_FONTS: OnceLock<Mutex<Vec<Arc<Vec<u8>>>>> = OnceLock::new();
static RASTER_FONTDB: OnceLock<RwLock<Arc<fontdb::Database>>> = OnceLock::new();

fn build_raster_fontdb(custom_fonts: &[Arc<Vec<u8>>]) -> Arc<fontdb::Database> {
    let mut db = fontdb::Database::new();
    let default_src: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(charts_rs::DEFAULT_FONT_DATA);
    db.load_font_source(fontdb::Source::Binary(default_src));
    for item in custom_fonts {
        let src: Arc<dyn AsRef<[u8]> + Send + Sync> = item.clone();
        db.load_font_source(fontdb::Source::Binary(src));
    }
    Arc::new(db)
}

fn raster_fontdb_lock() -> &'static RwLock<Arc<fontdb::Database>> {
    RASTER_FONTDB.get_or_init(|| RwLock::new(build_raster_fontdb(&[])))
}

fn get_raster_fontdb() -> Arc<fontdb::Database> {
    raster_fontdb_lock().read().clone()
}

/// Register custom font buffers for direct `resvg` rasterization and advance cache epoch.
pub fn register_fonts(datas: &[&[u8]]) {
    if datas.is_empty() {
        return;
    }
    let fonts_lock = CUSTOM_FONTS.get_or_init(|| Mutex::new(Vec::new()));
    let snapshot: Vec<Arc<Vec<u8>>> = {
        let mut guard = fonts_lock.lock();
        for data in datas {
            guard.push(Arc::new((*data).to_vec()));
        }
        guard.clone()
    };
    let db = build_raster_fontdb(&snapshot);
    *raster_fontdb_lock().write() = db;
    cache::bump_runtime_epoch();
}

pub fn render_svg_to_pixmap(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> HttpResult<tiny_skia::Pixmap> {
    let fontdb = get_raster_fontdb();
    let tree = usvg::Tree::from_str(
        svg,
        &usvg::Options {
            fontdb,
            ..Default::default()
        },
    )
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "charts_encoder"))?;

    let svg_size = tree.size().to_int_size();
    let svg_w = svg_size.width();
    let svg_h = svg_size.height();
    if svg_w == 0 || svg_h == 0 {
        return Err(HttpError::new_with_category(
            &format!("invalid SVG dimensions: {svg_w}x{svg_h}"),
            "charts_encoder",
        ));
    }

    let (out_w, out_h, sx, sy) = match (target_w, target_h) {
        (Some(w), Some(h)) => (w, h, w as f32 / svg_w as f32, h as f32 / svg_h as f32),
        (Some(w), None) => {
            let sx = w as f32 / svg_w as f32;
            let h = (svg_h as f32 * sx).round() as u32;
            (w, h, sx, sx)
        }
        (None, Some(h)) => {
            let sy = h as f32 / svg_h as f32;
            let w = (svg_w as f32 * sy).round() as u32;
            (w, h, sy, sy)
        }
        (None, None) => (svg_w, svg_h, 1.0, 1.0),
    };

    let mut pixmap = tiny_skia::Pixmap::new(out_w, out_h).ok_or_else(|| {
        HttpError::new_with_category(
            &format!("failed to allocate pixmap of size {out_w}x{out_h}"),
            "charts_encoder",
        )
    })?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(sx, sy),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap)
}

pub fn encode_svg_png(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> HttpResult<Vec<u8>> {
    let pixmap = render_svg_to_pixmap(svg, target_w, target_h)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let data = pixmap.take();
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .filter(|&len| data.len() >= len)
        .ok_or_else(|| HttpError::new_with_category("invalid pixmap buffer", "charts_encoder"))?;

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
    let pixmap = render_svg_to_pixmap(svg, target_w, target_h)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let data = pixmap.take();
    let rgba_image = image::RgbaImage::from_raw(width, height, data).ok_or_else(|| {
        HttpError::new_with_category("invalid pixmap buffer for webp", "charts_encoder")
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
    let pixmap = render_svg_to_pixmap(svg, target_w, target_h)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let data = pixmap.data();
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .filter(|&len| data.len() >= len)
        .ok_or_else(|| HttpError::new_with_category("invalid pixmap buffer", "charts_encoder"))?;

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
    let pixmap = render_svg_to_pixmap(svg, target_w, target_h)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let data = pixmap.data();
    let expected_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .filter(|&len| data.len() >= len)
        .ok_or_else(|| HttpError::new_with_category("invalid pixmap buffer", "charts_encoder"))?;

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
    let pixmap = render_svg_to_pixmap(svg, target_w, target_h)?;
    let (width, height) = (pixmap.width(), pixmap.height());
    let pixels = pixmap.data();
    Ok(quantize_rgba_pixels(pixels, width, height, quality)?)
}
