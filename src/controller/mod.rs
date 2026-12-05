use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Request, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use http_body_util::BodyExt;
use image::codecs::{avif::AvifEncoder, jpeg::JpegEncoder};
use image::{ExtendedColorType, ImageEncoder, ImageFormat, load};
use serde::Deserialize;
use serde::Serialize;
use snafu::{ResultExt, Snafu};
use std::io::Cursor;
use std::sync::Arc;

use crate::config::must_new_render_limits;
use crate::dist::{StaticFile, get_static_file};
use crate::error::{HttpError, HttpResult};
use crate::examples::{self, ExamplesCatalog};
use crate::llms;
use crate::maps;
use crate::short_link::ShortLinkService;
use charts_rs::{
    RenderLimits, svg_to_png, svg_to_png_with_size, svg_to_webp, svg_to_webp_with_size,
};

#[derive(Debug, Snafu)]
pub enum ImageError {
    #[snafu(display("Handle image {category}: {source}"))]
    Image {
        category: String,
        source: image::ImageError,
    },
    #[snafu(display("Handle image {category}: {source}"))]
    LodePNG {
        category: String,
        source: lodepng::Error,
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

// json响应的result
pub type JsonResult<T> = HttpResult<Json<T>>;

pub fn new_router_with_short_links(short_links: Arc<ShortLinkService>) -> Router {
    Router::new()
        .route("/ping", get(ping))
        .route("/llms.txt", get(get_llms_txt))
        .route("/llms-full.txt", get(get_llms_full_txt))
        .route("/api/charts", get(preview))
        .route("/api/charts/short-links", post(create_short_link))
        .route("/api/charts/short-links/{id}", get(get_short_link_meta))
        .route("/s/{id}", get(preview_short_link))
        .route("/api/basic-info", get(get_basic_info))
        .route("/api/examples", get(get_examples))
        .route("/api/sources/formats", get(get_source_formats))
        .route("/api/sources/convert", post(convert_source_http))
        .route("/api/fonts/default", get(get_default_font))
        .route("/api/charts/svg", post(chart_svg))
        .route("/api/charts/png", post(chart_png))
        .route("/api/charts/webp", post(chart_webp))
        .route("/api/charts/avif", post(chart_avif))
        .route("/api/charts/jpeg", post(chart_jpeg))
        .fallback(get(serve))
        .with_state(short_links)
}

#[derive(Deserialize)]
struct PrevieParams {
    opts: String,
    format: Option<String>,
    scale: Option<f32>,
}

#[derive(Deserialize, Default)]
struct ScaleQuery {
    scale: Option<f32>,
}

async fn preview(params: Query<PrevieParams>) -> HttpResult<Response> {
    let format = match params
        .format
        .clone()
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "png" => FormatType::Png,
        "webp" => FormatType::Webp,
        "avif" => FormatType::Avif,
        "jpeg" => FormatType::Jpeg,
        _ => FormatType::Svg,
    };
    render(params.opts.as_bytes().to_vec(), format, params.scale).await
}

/// 读取http body
async fn read_http_body(request: Request<Body>) -> HttpResult<Bytes> {
    let (_, body) = request.into_parts();
    let bytes = body
        .collect()
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "body_to_bytes"))?
        .to_bytes();
    Ok(bytes)
}

async fn ping() -> HttpResult<&'static str> {
    Ok("pong")
}

async fn serve(uri: Uri) -> StaticFile {
    let mut filename = &uri.path()[1..];
    // html无版本号，因此不设置缓存
    if filename.is_empty() {
        filename = "index.html";
    }
    get_static_file(filename)
}

#[derive(Debug, Clone, Serialize)]
struct BasicInfoResult {
    pub families: Vec<String>,
    pub themes: Vec<String>,
    pub maps: Vec<String>,
    pub chart_types: Vec<&'static str>,
    pub version: String,
    pub diagram_languages: Vec<charts_rs::DiagramLanguageInfo>,
    pub source_formats: Vec<charts_rs::SourceFormatInfo>,
}

async fn get_basic_info() -> JsonResult<BasicInfoResult> {
    maps::init_builtin_maps();
    // charts-rs按名称排序返回，将默认字体调整至最前
    let mut families = charts_rs::get_font_families()?;
    if let Some(index) = families
        .iter()
        .position(|item| item == charts_rs::DEFAULT_FONT_FAMILY)
    {
        let family = families.remove(index);
        families.insert(0, family);
    }
    // 主题的顺序不固定，按名称排序
    let mut themes = charts_rs::list_theme_name();
    themes.sort_unstable();
    let maps = charts_rs::list_geo_json();
    let chart_types = charts_rs::list_chart_types().to_vec();
    let diagram_languages = charts_rs::list_diagram_languages();
    let source_formats = charts_rs::list_source_formats();
    Ok(Json(BasicInfoResult {
        families,
        themes,
        maps,
        chart_types,
        version: charts_rs::version().to_string(),
        diagram_languages,
        source_formats,
    }))
}

async fn get_examples() -> JsonResult<&'static ExamplesCatalog> {
    maps::init_builtin_maps();
    Ok(Json(examples::catalog()))
}

async fn get_source_formats() -> JsonResult<Vec<charts_rs::SourceFormatInfo>> {
    Ok(Json(charts_rs::list_source_formats()))
}

fn markdown_response(body: String) -> Response {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/markdown; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=300"),
            ),
        ],
        body,
    )
        .into_response()
}

async fn get_llms_txt() -> HttpResult<Response> {
    let body = tokio::task::spawn_blocking(llms::render_llms_txt)
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "llms_task"))?;
    Ok(markdown_response(body))
}

async fn get_llms_full_txt() -> HttpResult<Response> {
    let body = tokio::task::spawn_blocking(llms::render_llms_full_txt)
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "llms_task"))?;
    Ok(markdown_response(body))
}

/// 返回图表默认使用的字体(Roboto)，
/// 浏览器若未安装该字体，svg中的文本会以其它字体展示，与服务端计算文本宽度所使用的字体不一致，
/// 因此提供给页面加载
async fn get_default_font() -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("font/ttf")),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=604800"),
            ),
        ],
        charts_rs::DEFAULT_FONT_DATA,
    )
        .into_response()
}

#[derive(Debug, Clone, Copy)]
pub enum FormatType {
    Svg,
    Png,
    Webp,
    Avif,
    Jpeg,
}

impl FormatType {
    /// 输出格式对应的mime类型
    pub fn mime(&self) -> &'static str {
        match self {
            FormatType::Svg => mime::IMAGE_SVG.as_ref(),
            FormatType::Png => mime::IMAGE_PNG.as_ref(),
            FormatType::Webp => "image/webp",
            FormatType::Avif => "image/avif",
            FormatType::Jpeg => mime::IMAGE_JPEG.as_ref(),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            FormatType::Svg => "svg",
            FormatType::Png => "png",
            FormatType::Webp => "webp",
            FormatType::Avif => "avif",
            FormatType::Jpeg => "jpeg",
        }
    }

    pub fn from_str_strict(raw: &str) -> HttpResult<Self> {
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "svg" => Ok(FormatType::Svg),
            "png" => Ok(FormatType::Png),
            "webp" => Ok(FormatType::Webp),
            "avif" => Ok(FormatType::Avif),
            "jpeg" | "jpg" => Ok(FormatType::Jpeg),
            other => Err(HttpError {
                message: format!(
                    "unsupported format `{other}`; expected svg, png, jpeg, webp, or avif"
                ),
                category: "charts".to_string(),
                code: "invalid_format".to_string(),
                ..Default::default()
            }),
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "svg" => Some(FormatType::Svg),
            "png" => Some(FormatType::Png),
            "webp" => Some(FormatType::Webp),
            "avif" => Some(FormatType::Avif),
            "jpeg" | "jpg" => Some(FormatType::Jpeg),
            _ => None,
        }
    }
}

pub const MIN_SCALE: f32 = 1.0;
pub const MAX_SCALE: f32 = 4.0;
pub const DEFAULT_HTTP_SCALE: f32 = 1.0;
pub const DEFAULT_MCP_SCALE: f32 = 2.0;

pub fn validate_scale(scale: f32) -> HttpResult<f32> {
    if !scale.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&scale) {
        return Err(HttpError {
            message: format!("scale must be between {MIN_SCALE} and {MAX_SCALE} (got {scale})"),
            category: "charts".to_string(),
            code: "invalid_scale".to_string(),
            ..Default::default()
        });
    }
    Ok(scale)
}

pub fn extract_and_strip_scale(value: &mut serde_json::Value) -> HttpResult<Option<f32>> {
    let Some(obj) = value.as_object_mut() else {
        return Ok(None);
    };
    let Some(raw) = obj.remove("scale") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(num) = raw.as_f64() else {
        return Err(HttpError {
            message: "scale must be a number between 1 and 4".to_string(),
            category: "charts".to_string(),
            code: "invalid_scale".to_string(),
            ..Default::default()
        });
    };
    validate_scale(num as f32).map(Some)
}

fn parse_svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut offset = 0;
    while let Some(pos) = tag[offset..].find(name) {
        let start = offset + pos;
        let after = start + name.len();
        let preceded_by_ws = start > 0 && bytes[start - 1].is_ascii_whitespace();
        if preceded_by_ws {
            let rest = tag[after..].trim_start();
            if let Some(after_eq) = rest.strip_prefix('=') {
                let after_eq = after_eq.trim_start();
                if let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'') {
                    let inner = &after_eq[1..];
                    if let Some(end) = inner.find(quote) {
                        return Some(&inner[..end]);
                    }
                }
            }
        }
        offset = after;
    }
    None
}

fn parse_svg_length(raw: &str) -> Option<f32> {
    let trimmed = raw.trim().strip_suffix("px").unwrap_or(raw.trim()).trim();
    let val = trimmed.parse::<f32>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val)
}

pub fn parse_svg_dimensions(svg: &str) -> Option<(f32, f32)> {
    let start = svg.find("<svg")?;
    let tag_end = svg[start..].find('>')? + start;
    let tag = &svg[start..=tag_end];
    if let (Some(w_raw), Some(h_raw)) =
        (parse_svg_attr(tag, "width"), parse_svg_attr(tag, "height"))
        && let (Some(w), Some(h)) = (parse_svg_length(w_raw), parse_svg_length(h_raw))
    {
        return Some((w, h));
    }
    if let Some(vb) = parse_svg_attr(tag, "viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() >= 4
            && nums[2].is_finite()
            && nums[2] > 0.0
            && nums[3].is_finite()
            && nums[3] > 0.0
        {
            return Some((nums[2], nums[3]));
        }
    }
    None
}

async fn render_from_bdoy(
    format: FormatType,
    query: ScaleQuery,
    req: Request<Body>,
) -> HttpResult<Response> {
    // TODO 是否校验content-type
    let buf = read_http_body(req).await?;
    render(buf.to_vec(), format, query.scale).await
}

/// `quality` 1–100 → (NeuQuant samplefac, 调色板颜色数, deflate level)。
/// 100 为 sample 1、256 色、deflate 9；80 为 sample 6、217 色、deflate 7；1 为 sample 30、64 色、deflate 1。
fn png_encode_settings(quality: u8) -> (i32, usize, u8) {
    let q = quality.clamp(1, 100);
    let sample_fac = 1 + (100 - i32::from(q)) * 29 / 99;
    let colors = 64 + (256 - 64) * (usize::from(q) - 1) / 99;
    let level = 1 + (u16::from(q) - 1) * 8 / 99;
    (sample_fac, colors, level as u8)
}

fn quantize_png(png: &[u8], quality: u8) -> Result<Vec<u8>, ImageError> {
    let (sample_fac, colors, level) = png_encode_settings(quality);
    let dynamic_image = load(Cursor::new(png), ImageFormat::Png).context(ImageSnafu {
        category: "load_image",
    })?;
    let rgba = dynamic_image.to_rgba8();
    let width = rgba.width() as usize;
    let height = rgba.height() as usize;
    if width == 0 || height == 0 {
        return Ok(png.to_vec());
    }
    let pixels = rgba.as_raw();
    let nq = color_quant::NeuQuant::new(sample_fac, colors, pixels);
    let indexed: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pix| nq.index_of(pix).min(colors - 1) as u8)
        .collect();
    let map = nq.color_map_rgba();
    let palette: Vec<lodepng::RGBA> = map
        .as_chunks::<4>()
        .0
        .iter()
        .take(colors)
        .map(|c| lodepng::RGBA::new(c[0], c[1], c[2], c[3]))
        .collect();
    let mut enc = lodepng::Encoder::new();
    enc.set_auto_convert(false);
    enc.settings_mut().set_level(level);
    enc.set_palette(&palette).context(LodePNGSnafu {
        category: "png_encoder",
    })?;
    enc.encode(&indexed, width, height).context(LodePNGSnafu {
        category: "png_encode",
    })
}

/// 将历史/缺省的图表与图语言类型别名规范化为 charts-rs 的规范类型名
pub fn normalize_chart_type(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed {
        "" => "bar",
        "multi_chart" => "multi",
        // guage为历史拼写，保留兼容
        "guage" => "gauge",
        "graphviz" => "dot",
        "puml" | "plant_uml" => "plantuml",
        "structurizr" => "c4",
        "bob" => "svgbob",
        "wave_drom" => "wavedrom",
        other => other,
    }
}

pub const DEFAULT_JPEG_QUALITY: u8 = 92;
pub const DEFAULT_AVIF_QUALITY: u8 = 90;

fn rasterize_svg_png(
    svg: &str,
    target_w: Option<u32>,
    target_h: Option<u32>,
) -> HttpResult<Vec<u8>> {
    Ok(match (target_w, target_h) {
        (None, None) => svg_to_png(svg)?,
        (w, h) => svg_to_png_with_size(svg, w, h)?,
    })
}

fn encode_jpeg_from_png(png: &[u8], quality: u8) -> Result<Vec<u8>, ImageError> {
    let dynamic_image = load(Cursor::new(png), ImageFormat::Png).context(ImageSnafu {
        category: "load_image",
    })?;
    let rgb = dynamic_image.to_rgb8();
    let q = if quality == 0 {
        DEFAULT_JPEG_QUALITY
    } else {
        quality.clamp(1, 100)
    };
    let mut buf = Vec::new();
    JpegEncoder::new_with_quality(&mut buf, q)
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            ExtendedColorType::Rgb8,
        )
        .context(ImageSnafu {
            category: "jpeg_encode",
        })?;
    Ok(buf)
}

fn encode_avif_from_png(png: &[u8], quality: u8) -> Result<Vec<u8>, ImageError> {
    let dynamic_image = load(Cursor::new(png), ImageFormat::Png).context(ImageSnafu {
        category: "load_image",
    })?;
    let rgba = dynamic_image.to_rgba8();
    let q = if quality == 0 {
        DEFAULT_AVIF_QUALITY
    } else {
        quality.clamp(1, 100)
    };
    let mut buf = Vec::new();
    AvifEncoder::new_with_speed_quality(&mut buf, 4, q)
        .write_image(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            ExtendedColorType::Rgba8,
        )
        .context(ImageSnafu {
            category: "avif_encode",
        })?;
    Ok(buf)
}

fn resolve_scaled_dimensions(
    svg: &str,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<(Option<u32>, Option<u32>)> {
    validate_scale(scale)?;
    if (scale - 1.0).abs() <= f32::EPSILON {
        return Ok((None, None));
    }
    let (w, h) = parse_svg_dimensions(svg).ok_or_else(|| {
        HttpError::new_with_category(
            "unable to determine SVG dimensions for scaled rasterization",
            "charts_encoder",
        )
    })?;
    let scaled_w = (w * scale).round();
    let scaled_h = (h * scale).round();
    if !scaled_w.is_finite() || !scaled_h.is_finite() || scaled_w <= 0.0 || scaled_h <= 0.0 {
        return Err(HttpError::new_with_category(
            "scaled raster dimensions must be positive",
            "charts_encoder",
        ));
    }
    if scaled_w > limits.max_canvas_side || scaled_h > limits.max_canvas_side {
        return Err(HttpError {
            message: format!(
                "scaled dimensions ({}x{}) exceed max_canvas_side ({})",
                scaled_w as u32, scaled_h as u32, limits.max_canvas_side
            ),
            category: "charts".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }
    Ok((Some(scaled_w as u32), Some(scaled_h as u32)))
}

pub fn encode_svg(
    svg: &str,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<Bytes> {
    if matches!(format, FormatType::Svg) {
        return Ok(Bytes::from(svg.to_owned()));
    }
    let (target_w, target_h) = resolve_scaled_dimensions(svg, scale, limits)?;

    let data = match format {
        FormatType::Svg => unreachable!(),
        FormatType::Webp => match (target_w, target_h) {
            (None, None) => Bytes::from(svg_to_webp(svg)?),
            (w, h) => Bytes::from(svg_to_webp_with_size(svg, w, h)?),
        },
        FormatType::Avif => {
            let png = rasterize_svg_png(svg, target_w, target_h)?;
            Bytes::from(encode_avif_from_png(&png, quality)?)
        }
        FormatType::Jpeg => {
            let png = rasterize_svg_png(svg, target_w, target_h)?;
            Bytes::from(encode_jpeg_from_png(&png, quality)?)
        }
        FormatType::Png => {
            let data = rasterize_svg_png(svg, target_w, target_h)?;
            if quality == 0 {
                Bytes::from(data)
            } else {
                Bytes::from(quantize_png(&data, quality)?)
            }
        }
    };
    Ok(data)
}

pub fn render_chart_value(
    chart_type: &str,
    value: &serde_json::Value,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<Bytes> {
    maps::init_builtin_maps();
    let canonical = normalize_chart_type(chart_type);
    let svg = charts_rs::render_chart_from_value_with_limits(canonical, value, limits)?;
    encode_svg(&svg, format, quality, scale, limits)
}

async fn render(
    params: Vec<u8>,
    format: FormatType,
    query_scale: Option<f32>,
) -> HttpResult<Response> {
    let data =
        tokio::task::spawn_blocking(move || render_chart_with_scale(&params, format, query_scale))
            .await
            .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;
    let content_type = HeaderValue::from_static(format.mime());
    Ok(([(header::CONTENT_TYPE, content_type)], data).into_response())
}

/// 根据json参数生成图表，返回对应格式的数据
#[cfg(test)]
pub fn render_chart(params: &[u8], format: FormatType) -> HttpResult<Bytes> {
    render_chart_with_scale(params, format, None)
}

pub fn render_chart_with_scale(
    params: &[u8],
    format: FormatType,
    query_scale: Option<f32>,
) -> HttpResult<Bytes> {
    let limits = must_new_render_limits();
    if params.len() > limits.max_json_bytes {
        return Err(HttpError {
            message: format!(
                "JSON payload ({} bytes) exceeds max_json_bytes ({})",
                params.len(),
                limits.max_json_bytes
            ),
            category: "charts".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }
    let json = std::string::String::from_utf8_lossy(params);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let scale = match query_scale {
        Some(q) => validate_scale(q)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };
    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    let mut quality: u8 = 0;
    if let Some(q) = value.get("quality").and_then(|item| item.as_u64()) {
        quality = q.min(100) as u8;
    }
    render_chart_value(&chart_type, &value, format, quality, scale, &limits)
}

async fn chart_svg(Query(query): Query<ScaleQuery>, req: Request<Body>) -> HttpResult<Response> {
    render_from_bdoy(FormatType::Svg, query, req).await
}

async fn chart_png(Query(query): Query<ScaleQuery>, req: Request<Body>) -> HttpResult<Response> {
    render_from_bdoy(FormatType::Png, query, req).await
}

async fn chart_webp(Query(query): Query<ScaleQuery>, req: Request<Body>) -> HttpResult<Response> {
    render_from_bdoy(FormatType::Webp, query, req).await
}

async fn chart_avif(Query(query): Query<ScaleQuery>, req: Request<Body>) -> HttpResult<Response> {
    render_from_bdoy(FormatType::Avif, query, req).await
}

async fn chart_jpeg(Query(query): Query<ScaleQuery>, req: Request<Body>) -> HttpResult<Response> {
    render_from_bdoy(FormatType::Jpeg, query, req).await
}

#[derive(Deserialize, Default)]
struct ConvertSourceQuery {
    format: Option<String>,
    render: Option<String>,
    scale: Option<f32>,
    theme: Option<String>,
    font_family: Option<String>,
    title_text: Option<String>,
    compact: Option<bool>,
}

#[derive(Deserialize)]
struct ConvertSourceRequest {
    format: String,
    input: String,
    #[serde(default)]
    render: Option<String>,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    font_family: Option<String>,
    #[serde(default)]
    title_text: Option<String>,
    #[serde(default)]
    compact: Option<bool>,
}

#[derive(Serialize)]
struct ConvertSourceResponse {
    format: &'static str,
    language: &'static str,
    source: String,
}

async fn convert_source_http(
    Query(query): Query<ConvertSourceQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    let limits = must_new_render_limits();
    let buf = read_http_body(req).await?;
    if buf.len() > limits.max_json_bytes {
        return Err(HttpError {
            message: format!(
                "Input payload ({} bytes) exceeds max_json_bytes ({})",
                buf.len(),
                limits.max_json_bytes
            ),
            category: "sources".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }

    let (format_str, input, render_fmt, scale_opt, theme, font_family, title_text, compact) =
        if let Some(q_fmt) = query.format {
            (
                q_fmt,
                std::string::String::from_utf8_lossy(&buf).into_owned(),
                query.render,
                query.scale,
                query.theme,
                query.font_family,
                query.title_text,
                query.compact,
            )
        } else {
            let payload: ConvertSourceRequest = serde_json::from_slice(&buf)?;
            (
                payload.format,
                payload.input,
                query.render.or(payload.render),
                query.scale.or(payload.scale),
                query.theme.or(payload.theme),
                query.font_family.or(payload.font_family),
                query.title_text.or(payload.title_text),
                query.compact.or(payload.compact),
            )
        };

    let source_fmt = charts_rs::SourceFormat::parse(&format_str).ok_or_else(|| HttpError {
        message: format!("unsupported source format `{format_str}`"),
        category: "sources".to_string(),
        code: "invalid_source_format".to_string(),
        ..Default::default()
    })?;

    let converted =
        tokio::task::spawn_blocking(move || charts_rs::convert_source(source_fmt, &input))
            .await
            .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    if let Some(raw_fmt) = render_fmt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let out_format = FormatType::from_str_strict(raw_fmt)?;
        let scale = match scale_opt {
            Some(s) => validate_scale(s)?,
            None => DEFAULT_HTTP_SCALE,
        };
        let lang = converted.language.as_str();
        let mut opts = serde_json::Map::new();
        opts.insert(
            "type".to_string(),
            serde_json::Value::String(lang.to_string()),
        );
        opts.insert(
            "source".to_string(),
            serde_json::Value::String(converted.source),
        );
        opts.insert("allow_links".to_string(), serde_json::Value::Bool(false));
        if let Some(t) = theme.filter(|s| !s.trim().is_empty()) {
            opts.insert("theme".to_string(), serde_json::Value::String(t));
        }
        if let Some(f) = font_family.filter(|s| !s.trim().is_empty()) {
            opts.insert("font_family".to_string(), serde_json::Value::String(f));
        }
        if let Some(title) = title_text.filter(|s| !s.trim().is_empty()) {
            opts.insert("title_text".to_string(), serde_json::Value::String(title));
        }
        if let Some(c) = compact {
            opts.insert("compact".to_string(), serde_json::Value::Bool(c));
        }
        let value = serde_json::Value::Object(opts);
        let data = tokio::task::spawn_blocking(move || {
            render_chart_value(lang, &value, out_format, 0, scale, &limits)
        })
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;
        return Ok((
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static(out_format.mime()),
            )],
            data,
        )
            .into_response());
    }

    Ok(Json(ConvertSourceResponse {
        format: source_fmt.as_str(),
        language: converted.language.as_str(),
        source: converted.source,
    })
    .into_response())
}

#[derive(Deserialize, Default)]
struct CreateShortLinkQuery {
    format: Option<String>,
    scale: Option<f32>,
    ttl: Option<u64>,
}

#[derive(Deserialize, Default)]
struct PreviewShortLinkQuery {
    format: Option<String>,
    scale: Option<f32>,
}

#[derive(Serialize)]
struct CreateShortLinkResponse {
    id: String,
    path: String,
    url: String,
    format: String,
    scale: f32,
    ttl: Option<u64>,
    expires_at: Option<i64>,
}

#[derive(Serialize)]
struct ShortLinkMetaResponse {
    id: String,
    path: String,
    format: String,
    scale: f32,
    options: serde_json::Value,
    created_at: i64,
    expires_at: Option<i64>,
}

fn short_link_not_found() -> HttpError {
    HttpError {
        message: "short link not found or expired".to_string(),
        category: "short_link".to_string(),
        code: "not_found".to_string(),
        status: 404,
        extra: None,
    }
}

fn parse_short_link_id_and_ext(raw: &str) -> (&str, Option<FormatType>) {
    match raw.split_once('.') {
        Some((id, ext)) => (id, FormatType::from_extension(ext)),
        None => (raw, None),
    }
}

fn build_short_link_url(base_url: &str, headers: &HeaderMap, path: &str) -> String {
    if !base_url.is_empty() {
        return format!("{base_url}{path}");
    }
    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|p| *p == "http" || *p == "https")
            .unwrap_or("http");
        return format!("{proto}://{host}{path}");
    }
    path.to_string()
}

async fn create_short_link(
    State(short_links): State<Arc<ShortLinkService>>,
    Query(query): Query<CreateShortLinkQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Json<CreateShortLinkResponse>> {
    let format = FormatType::from_str_strict(query.format.as_deref().unwrap_or("svg"))?;
    short_links.resolve_ttl(query.ttl)?;
    let limits = must_new_render_limits();
    let buf = read_http_body(req).await?;
    if buf.len() > limits.max_json_bytes {
        return Err(HttpError {
            message: format!(
                "JSON payload ({} bytes) exceeds max_json_bytes ({})",
                buf.len(),
                limits.max_json_bytes
            ),
            category: "charts".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }
    let json = std::string::String::from_utf8_lossy(&buf);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let scale = match query.scale {
        Some(q) => validate_scale(q)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };

    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    let value_for_render = value.clone();
    tokio::task::spawn_blocking(move || -> HttpResult<()> {
        maps::init_builtin_maps();
        let canonical = normalize_chart_type(&chart_type);
        let issues =
            charts_rs::validate_chart_json_with_limits(canonical, &value_for_render, &limits)?;
        if !issues.is_empty() {
            let messages: Vec<String> = issues
                .into_iter()
                .map(|issue| format!("{}: {}", issue.path, issue.message))
                .collect();
            return Err(HttpError {
                message: messages[0].clone(),
                category: "charts".to_string(),
                code: "validation_failed".to_string(),
                extra: Some(messages),
                ..Default::default()
            });
        }
        // Trial-render SVG (and check raster scale bounds) before persisting so created links always render.
        let svg =
            charts_rs::render_chart_from_value_with_limits(canonical, &value_for_render, &limits)?;
        if !matches!(format, FormatType::Svg) {
            resolve_scaled_dimensions(&svg, scale, &limits)?;
        }
        Ok(())
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    let created = short_links
        .create(format.as_str(), scale, value, query.ttl)
        .await?;
    let url = build_short_link_url(short_links.base_url(), &headers, &created.path);

    Ok(Json(CreateShortLinkResponse {
        id: created.id,
        path: created.path,
        url,
        format: created.format,
        scale: created.scale,
        ttl: created.ttl,
        expires_at: created.expires_at,
    }))
}

async fn get_short_link_meta(
    State(short_links): State<Arc<ShortLinkService>>,
    Path(raw_id): Path<String>,
) -> HttpResult<Json<ShortLinkMetaResponse>> {
    let (clean_id, ext_format) = parse_short_link_id_and_ext(&raw_id);
    let record = short_links
        .get(clean_id)
        .await?
        .ok_or_else(short_link_not_found)?;
    let format = ext_format
        .map(|fmt| fmt.as_str().to_string())
        .unwrap_or(record.format);
    Ok(Json(ShortLinkMetaResponse {
        path: format!("/s/{clean_id}"),
        id: clean_id.to_string(),
        format,
        scale: record.scale,
        options: record.options,
        created_at: record.created_at,
        expires_at: record.expires_at,
    }))
}

async fn preview_short_link(
    State(short_links): State<Arc<ShortLinkService>>,
    Path(raw_id): Path<String>,
    Query(query): Query<PreviewShortLinkQuery>,
) -> HttpResult<Response> {
    let (id, ext_format) = parse_short_link_id_and_ext(&raw_id);
    let record = short_links
        .get(id)
        .await?
        .ok_or_else(short_link_not_found)?;
    let format = match query
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => FormatType::from_str_strict(raw)?,
        None => match ext_format {
            Some(fmt) => fmt,
            None => FormatType::from_str_strict(&record.format)?,
        },
    };
    let scale = match query.scale {
        Some(s) => validate_scale(s)?,
        None => record.scale,
    };
    let remaining_ttl = record
        .expires_at
        .map(|exp| (exp - Utc::now().timestamp()).clamp(1, 300))
        .unwrap_or(300);
    let cache_control = HeaderValue::from_str(&format!("public, max-age={remaining_ttl}"))
        .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60"));

    let data = tokio::task::spawn_blocking(move || {
        let limits = must_new_render_limits();
        let chart_type = record
            .options
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or_default();
        let quality: u8 = record
            .options
            .get("quality")
            .and_then(|item| item.as_u64())
            .map(|q| q.min(100) as u8)
            .unwrap_or(0);
        render_chart_value(chart_type, &record.options, format, quality, scale, &limits)
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(format.mime()),
            ),
            (header::CACHE_CONTROL, cache_control),
        ],
        data,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    fn gradient_png() -> Vec<u8> {
        let image = RgbaImage::from_fn(48, 32, |x, y| {
            image::Rgba([(x * 5) as u8, (y * 7) as u8, 90, 255])
        });
        let mut buf = Cursor::new(Vec::new());
        image
            .write_to(&mut buf, ImageFormat::Png)
            .expect("encode gradient");
        buf.into_inner()
    }

    fn assert_png(data: &[u8], width: u32, height: u32) {
        assert_eq!(&data[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let image = load(Cursor::new(data), ImageFormat::Png).expect("decode png");
        assert_eq!((image.width(), image.height()), (width, height));
    }

    fn unique_colors(data: &[u8]) -> usize {
        let image = load(Cursor::new(data), ImageFormat::Png)
            .expect("decode png")
            .into_rgba8();
        let mut colors = std::collections::HashSet::new();
        for pixel in image.pixels() {
            colors.insert([pixel[0], pixel[1], pixel[2], pixel[3]]);
        }
        colors.len()
    }

    #[test]
    fn png_encode_settings_follows_quality() {
        assert_eq!(png_encode_settings(1), (30, 64, 1));
        assert_eq!(png_encode_settings(80), (6, 217, 7));
        assert_eq!(png_encode_settings(100), (1, 256, 9));
        assert_eq!(png_encode_settings(0), png_encode_settings(1));
        assert_eq!(png_encode_settings(255), png_encode_settings(100));
    }

    #[test]
    fn quantize_png_is_valid_and_smaller() {
        let raw = gradient_png();
        let low = quantize_png(&raw, 40).expect("q40");
        let mid = quantize_png(&raw, 80).expect("q80");
        let high = quantize_png(&raw, 100).expect("q100");
        for data in [&low, &mid, &high] {
            assert_png(data, 48, 32);
        }
        let (low_n, mid_n, high_n) = (
            unique_colors(&low),
            unique_colors(&mid),
            unique_colors(&high),
        );
        let (_, low_cap, _) = png_encode_settings(40);
        let (_, mid_cap, _) = png_encode_settings(80);
        let (_, high_cap, _) = png_encode_settings(100);
        assert!(low_n <= low_cap && mid_n <= mid_cap && high_n <= high_cap);
        assert!(low_n < high_n);
        assert_ne!(low, mid);
        assert_ne!(mid, high);
    }

    #[test]
    fn render_chart_png_quality_changes_output() {
        let chart = |quality: Option<&str>| {
            let q = quality
                .map(|value| format!(r#","quality":{value}"#))
                .unwrap_or_default();
            format!(
                r#"{{"type":"bar","width":80,"height":48{q},"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
            )
        };
        let omitted = render_chart(chart(None).as_bytes(), FormatType::Png).expect("default");
        let raw = render_chart(chart(Some("0")).as_bytes(), FormatType::Png).expect("q0");
        let mid = render_chart(chart(Some("80")).as_bytes(), FormatType::Png).expect("q80");
        let high = render_chart(chart(Some("150")).as_bytes(), FormatType::Png).expect("q150");
        let best = render_chart(chart(Some("100")).as_bytes(), FormatType::Png).expect("q100");
        let defaulted = render_chart(
            br#"{"type":"bar","width":80,"height":48,"quality":80.5,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#,
            FormatType::Png,
        )
        .expect("float");
        assert_eq!(omitted, raw);
        assert_eq!(defaulted, raw);
        assert_png(&raw, 80, 48);
        assert_png(&mid, 80, 48);
        assert!(raw.len() > mid.len());
        assert_eq!(high, best);
    }

    #[test]
    fn render_chart_jpeg_quality_changes_output() {
        let chart = |quality: Option<&str>| {
            let q = quality
                .map(|value| format!(r#","quality":{value}"#))
                .unwrap_or_default();
            format!(
                r#"{{"type":"bar","width":80,"height":48{q},"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
            )
        };
        let default_jpg =
            render_chart(chart(None).as_bytes(), FormatType::Jpeg).expect("default jpg");
        let q92 = render_chart(chart(Some("92")).as_bytes(), FormatType::Jpeg).expect("q92");
        let low = render_chart(chart(Some("40")).as_bytes(), FormatType::Jpeg).expect("q40");
        assert_eq!(&default_jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(default_jpg, q92);
        assert!(q92.len() > low.len());

        let jpg_2x = render_chart_with_scale(chart(None).as_bytes(), FormatType::Jpeg, Some(2.0))
            .expect("jpg 2x");
        let decoded = load(Cursor::new(&jpg_2x), ImageFormat::Jpeg).expect("decode jpg 2x");
        assert_eq!((decoded.width(), decoded.height()), (160, 96));
    }

    #[test]
    fn render_chart_scale_produces_hidpi_raster_and_enforces_limits() {
        let with_body_scale = br#"{"type":"bar","width":80,"height":48,"scale":2,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let scaled_2x = render_chart(with_body_scale, FormatType::Png).expect("body scale 2");
        assert_png(&scaled_2x, 160, 96);

        let query_override =
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(3.0)).expect("query 3");
        assert_png(&query_override, 240, 144);

        let fractional =
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(1.5)).expect("1.5x");
        assert_png(&fractional, 120, 72);

        // SVG ignores valid scale factors cleanly.
        let svg_ignored =
            render_chart_with_scale(with_body_scale, FormatType::Svg, Some(3.0)).expect("svg");
        assert!(svg_ignored.starts_with(b"<svg"));

        // Auto-sized Mermaid diagrams scale from intrinsic SVG dimensions.
        let mermaid = br#"{"type":"mermaid","source":"flowchart LR\n  A[Start] --> B[Done]"}"#;
        let mermaid_1x = render_chart_with_scale(mermaid, FormatType::Png, None).expect("m 1x");
        let mermaid_2x =
            render_chart_with_scale(mermaid, FormatType::Png, Some(2.0)).expect("m 2x");
        let img1 = load(Cursor::new(&mermaid_1x), ImageFormat::Png).expect("decode 1x");
        let img2 = load(Cursor::new(&mermaid_2x), ImageFormat::Png).expect("decode 2x");
        assert_eq!(
            (img2.width(), img2.height()),
            (img1.width() * 2, img1.height() * 2)
        );

        // Out-of-range and non-numeric scales are rejected.
        for bad in [
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(0.5)),
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(5.0)),
            render_chart(
                br#"{"type":"bar","scale":"2","x_axis_data":["a"],"series_list":[{"name":"A","data":[1]}]}"#,
                FormatType::Png,
            ),
        ] {
            assert_eq!(bad.unwrap_err().code, "invalid_scale");
        }

        // Scaling beyond max_canvas_side is rejected.
        let near_limit = br#"{"type":"bar","width":5000,"height":400,"x_axis_data":["a"],"series_list":[{"name":"A","data":[1]}]}"#;
        let err = render_chart_with_scale(near_limit, FormatType::Png, Some(2.0)).unwrap_err();
        assert_eq!(err.code, "limit_exceeded");
    }

    #[test]
    fn render_chart_accepts_charts_rs_2_2_options() {
        let samples: &[&[u8]] = &[
            br#"{"type":"radar","width":80,"height":80,"shape":"circle","indicators":[{"name":"A","min":1,"max":10},{"name":"B","max":10},{"name":"C","max":10}],"series_list":[{"name":"S","data":[5,6,7]}]}"#,
            br#"{"type":"scatter","width":120,"height":80,"contour":{},"marginal":{},"series_list":[{"name":"A","data":[1,2,3,4,5,6]}]}"#,
            br#"{"type":"line","width":80,"height":48,"x_axis_data":["a","b","c"],"series_list":[{"name":"A","data":[1,3,2],"mark_points":[{"category":"index","index":1}]}]}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(
                svg.windows(4).any(|w| w == b"<svg"),
                "{}",
                String::from_utf8_lossy(svg.as_ref())
            );
        }
    }

    #[test]
    fn render_chart_supports_mermaid_aliases_and_demo_map() {
        let samples: &[&[u8]] = &[
            br#"{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B[(DB)]"}"#,
            br#"{"type":"multi_chart","child_charts":[{"type":"bar","x_axis_data":["A"],"series_list":[{"name":"S","data":[1]}]}]}"#,
            br#"{"type":"multi","child_charts":[{"type":"pie","series_list":[{"name":"A","data":[10]}]}]}"#,
            br#"{"type":"guage","series_list":[{"name":"CPU","data":[72]}]}"#,
            br#"{"type":"map","geo_json":"demo","data":[["Alder",10],["Birch",20]]}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(svg.starts_with(b"<svg"));
        }
    }

    #[test]
    fn render_chart_supports_charts_rs_2_5_types_and_dot_errors() {
        let samples: &[&[u8]] = &[
            br#"{"type":"stat","items":[{"label":"Orders","value":3204,"delta":12.5,"sparkline":[3,4,5]}]}"#,
            br#"{"type":"timeline","periods":[{"label":"Q1","events":["Beta"]},{"label":"Q2","events":["GA"]}]}"#,
            br#"{"type":"word_cloud","words":[{"name":"Rust","value":95},{"name":"DOT","value":70}]}"#,
            br#"{"type":"dot","source":"digraph { rankdir=LR; Client -> Gateway -> Database; }"}"#,
            br#"{"type":"dot","source":"graph { A -- B; B -- C; }"}"#,
            br#"{"type":"mermaid","source":"gitGraph\n  commit id: \"init\"\n  branch dev\n  commit id: \"feat\""}"#,
            br#"{"type":"mermaid","source":"architecture-beta\n  service gw(gateway)[Gateway]\n  service db(database)[DB]\n  gw:R --> L:db"}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(svg.starts_with(b"<svg"));
        }

        let bad_dot = br#"{"type":"dot","source":"digraph { A -> ; }"}"#;
        let err = render_chart(bad_dot, FormatType::Svg).unwrap_err();
        assert_eq!(err.category, "dot");
        assert_eq!(err.code, "dot");
    }

    #[test]
    fn render_chart_enforces_render_limits() {
        let oversized = serde_json::json!({
            "type": "bar",
            "width": 20000,
            "x_axis_data": ["a"],
            "series_list": [{"name": "A", "data": [1]}]
        });
        let err = render_chart(oversized.to_string().as_bytes(), FormatType::Svg).unwrap_err();
        assert!(err.message.contains("max_canvas_side"));
    }

    #[tokio::test]
    async fn short_link_routes_create_fetch_and_render() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(32));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 32,
                base_url: "https://charts.example.com".to_string(),
            },
        ));
        let app = new_router_with_short_links(svc);

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/charts/short-links?format=svg&ttl=120")
            .body(Body::from(chart_body))
            .unwrap();
        let create_res = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 10);
        assert_eq!(created["path"], format!("/s/{id}"));
        assert_eq!(created["url"], format!("https://charts.example.com/s/{id}"));
        assert_eq!(created["ttl"], 120);

        // Fetch stored JSON metadata.
        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_bytes = meta_res.into_body().collect().await.unwrap().to_bytes();
        let meta: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
        assert_eq!(meta["options"]["width"], 80);

        // Preview as default SVG.
        let svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(
            svg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let svg_bytes = svg_res.into_body().collect().await.unwrap().to_bytes();
        assert!(svg_bytes.starts_with(b"<svg"));

        // Override preview format & HiDPI scale on the short link.
        let png_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}?format=png&scale=2"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(png_res.status(), StatusCode::OK);
        assert_eq!(
            png_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let png_bytes = png_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&png_bytes, 160, 96);

        // Unknown ID returns 404.
        for path in ["/s/missingId1", "/api/charts/short-links/missingId1"] {
            let not_found = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
        }

        // Invalid options or oversized TTL fail pre-validation with 400.
        let bad_chart_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png")
                    .body(Body::from(r#"{"type":"bar","theme":"bogus"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_chart_res.status(), StatusCode::BAD_REQUEST);

        let bad_ttl_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?ttl=999999")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_ttl_res.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn short_link_routes_handle_permanent_store_without_ttl() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkRecord, ShortLinkStore, StoreFuture};
        use axum::http::StatusCode;
        use std::time::Duration;
        use tower::ServiceExt;

        struct PermanentMockStore {
            inner: MemoryStore,
        }

        impl ShortLinkStore for PermanentMockStore {
            fn backend_name(&self) -> &'static str {
                "postgres"
            }

            fn supports_ttl(&self) -> bool {
                false
            }

            fn insert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<bool, String>> {
                assert!(ttl.is_none());
                assert!(record.expires_at.is_none());
                self.inner.insert(id, record, None)
            }

            fn get<'a>(
                &'a self,
                id: &'a str,
            ) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
                self.inner.get(id)
            }
        }

        let store: Arc<dyn ShortLinkStore> = Arc::new(PermanentMockStore {
            inner: MemoryStore::new(16),
        });
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: "postgres".to_string(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
            },
        ));
        let app = new_router_with_short_links(svc);

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&ttl=999999")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        assert!(created["ttl"].is_null());
        assert!(created["expires_at"].is_null());

        let id = created["id"].as_str().unwrap();
        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_bytes = meta_res.into_body().collect().await.unwrap().to_bytes();
        let meta: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
        assert!(meta["expires_at"].is_null());

        let svg_res = app
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(
            svg_res.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=300"
        );
    }

    #[tokio::test]
    async fn short_link_creation_requires_successful_svg_render_and_scale_bounds() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkRecord, ShortLinkStore, StoreFuture};
        use axum::http::StatusCode;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tower::ServiceExt;

        struct CountingStore {
            inner: MemoryStore,
            inserts: AtomicUsize,
        }

        impl ShortLinkStore for CountingStore {
            fn get<'a>(
                &'a self,
                id: &'a str,
            ) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
                self.inner.get(id)
            }

            fn insert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<bool, String>> {
                self.inserts.fetch_add(1, Ordering::SeqCst);
                self.inner.insert(id, record, ttl)
            }
        }

        let store = Arc::new(CountingStore {
            inner: MemoryStore::new(16),
            inserts: AtomicUsize::new(0),
        });
        let svc = Arc::new(ShortLinkService::new(
            store.clone(),
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
            },
        ));
        let app = new_router_with_short_links(svc);

        // 1. Render-failing payloads must return 400 and never persist a short link.
        let bad_mermaid = r#"{"type":"mermaid","source":"not_a_real_diagram\n  a --> b"}"#;
        let bad_mermaid_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .body(Body::from(bad_mermaid))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_mermaid_res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        let missing_map = r#"{"type":"map","geo_json":"nonexistent_map_for_short_link_test","series_list":[{"name":"A","data":[{"name":"X","value":1}]}]}"#;
        let missing_map_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .body(Body::from(missing_map))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_map_res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        // 2. Unscaled width within max_canvas_side, but width * scale > max_canvas_side for PNG -> 400 limit_exceeded.
        let side = (must_new_render_limits().max_canvas_side * 0.6).round() as u32;
        let wide_chart = format!(
            r#"{{"type":"bar","width":{side},"height":200,"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
        );
        let scaled_png_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png&scale=2")
                    .body(Body::from(wide_chart.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(scaled_png_res.status(), StatusCode::BAD_REQUEST);
        let err_bytes = scaled_png_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let err_json: serde_json::Value = serde_json::from_slice(&err_bytes).unwrap();
        assert_eq!(err_json["code"], "limit_exceeded");
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        // 3. Same wide payload requested as SVG succeeds (scale does not affect vector SVG bounds).
        let svg_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&scale=2")
                    .body(Body::from(wide_chart))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn static_favicon_and_index_assets_are_served() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let index_res = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(index_res.status(), StatusCode::OK);
        let index_ct = index_res
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(index_ct.contains("text/html"));
        let index_bytes = index_res.into_body().collect().await.unwrap().to_bytes();
        let index_html = String::from_utf8_lossy(&index_bytes);
        assert!(index_html.contains("favicon.svg"));
        assert!(index_html.contains("favicon.ico"));
        assert!(index_html.contains("apple-touch-icon.png"));

        let svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/favicon.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(
            svg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let svg_bytes = svg_res.into_body().collect().await.unwrap().to_bytes();
        assert!(svg_bytes.starts_with(b"<svg"));

        let ico_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/favicon.ico")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ico_res.status(), StatusCode::OK);
        let ico_ct = ico_res
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            ico_ct.contains("icon"),
            "unexpected favicon.ico Content-Type: {ico_ct}"
        );
        let ico_bytes = ico_res.into_body().collect().await.unwrap().to_bytes();
        assert!(ico_bytes.starts_with(&[0, 0, 1, 0]));

        let touch_res = app
            .oneshot(
                Request::builder()
                    .uri("/apple-touch-icon.png")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(touch_res.status(), StatusCode::OK);
        assert_eq!(
            touch_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let touch_bytes = touch_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&touch_bytes, 180, 180);
    }

    #[tokio::test]
    async fn short_link_extension_overrides_format_and_falls_back_when_unknown() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
            },
        ));
        let app = new_router_with_short_links(svc);

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png&scale=2")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        let id = created["id"].as_str().unwrap().to_string();

        // Stored format (png at 2x = 160x96).
        let default_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(default_res.status(), StatusCode::OK);
        assert_eq!(
            default_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let default_bytes = default_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&default_bytes, 160, 96);

        // .svg and .SVG suffixes override stored png format.
        for path in [format!("/s/{id}.svg"), format!("/s/{id}.SVG")] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                res.headers().get(header::CONTENT_TYPE).unwrap(),
                mime::IMAGE_SVG.as_ref()
            );
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.starts_with(b"<svg"));
        }

        // .jpg and .webp suffixes override stored png format.
        let jpg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.jpg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(jpg_res.status(), StatusCode::OK);
        assert_eq!(
            jpg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_JPEG.as_ref()
        );
        let jpg_bytes = jpg_res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&jpg_bytes[..2], &[0xFF, 0xD8]);

        let webp_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.webp"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(webp_res.status(), StatusCode::OK);
        assert_eq!(
            webp_res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/webp"
        );

        // Unrecognized or empty suffixes fall back to the stored format (png 2x).
        for path in [
            format!("/s/{id}.unknown"),
            format!("/s/{id}.tar.gz"),
            format!("/s/{id}."),
        ] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                res.headers().get(header::CONTENT_TYPE).unwrap(),
                mime::IMAGE_PNG.as_ref()
            );
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            assert_png(&bytes, 160, 96);
        }

        // Explicit ?format= query parameter wins over extension suffix.
        let query_wins = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.svg?format=jpeg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query_wins.status(), StatusCode::OK);
        assert_eq!(
            query_wins.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_JPEG.as_ref()
        );

        // Missing or empty IDs with suffix return 404.
        for path in ["/s/missingId1.svg", "/s/.svg"] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NOT_FOUND);
        }

        // Metadata endpoint also parses optional extension suffixes cleanly.
        let meta_svg = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}.svg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_svg.status(), StatusCode::OK);
        let meta_svg_json: serde_json::Value =
            serde_json::from_slice(&meta_svg.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(meta_svg_json["id"], id);
        assert_eq!(meta_svg_json["format"], "svg");

        let meta_unknown = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}.unknown"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_unknown.status(), StatusCode::OK);
        let meta_unknown_json: serde_json::Value =
            serde_json::from_slice(&meta_unknown.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(meta_unknown_json["format"], "png");
    }

    #[tokio::test]
    async fn render_chart_and_sources_support_charts_rs_2_6_diagrams_and_transpilers() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        // 1. All six new 2.6 diagram languages render through render_chart_with_scale + aliases normalize cleanly.
        for (raw_type, normalized, payload) in [
            (
                "dbml",
                "dbml",
                r#"{"type":"dbml","source":"Table users { id int [pk] }\nTable orders { id int [pk]\n user_id int [ref: > users.id] }"}"#,
            ),
            (
                "wavedrom",
                "wavedrom",
                r#"{"type":"wavedrom","source":"{ signal: [{ name: 'clk', wave: 'p...' }, { name: 'req', wave: '01.0' }] }"}"#,
            ),
            (
                "svgbob",
                "svgbob",
                r#"{"type":"svgbob","source":"+---+     +---+\n| A | --> | B |\n+---+     +---+"}"#,
            ),
            (
                "puml",
                "plantuml",
                r#"{"type":"puml","source":"@startuml\nAlice -> Bob : Hi\n@enduml"}"#,
            ),
            (
                "structurizr",
                "c4",
                r#"{"type":"structurizr","source":"workspace {\n  model {\n    u = person \"User\"\n    s = softwareSystem \"App\"\n    u -> s \"Uses\"\n  }\n  views {\n    systemContext s {\n      include *\n      autoLayout lr\n    }\n  }\n}"}"#,
            ),
            (
                "d2",
                "d2",
                r#"{"type":"d2","source":"web -> api: HTTPS\napi -> db: SQL"}"#,
            ),
        ] {
            assert_eq!(normalize_chart_type(raw_type), normalized);
            let svg = render_chart(payload.as_bytes(), FormatType::Svg)
                .unwrap_or_else(|err| panic!("failed rendering {raw_type}: {}", err.message));
            assert!(svg.starts_with(b"<svg"));
        }

        // 2. Diagram errors preserve language-specific category in HttpError.
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let bad_dbml = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(r#"{"type":"dbml","source":"Table broken {"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_dbml.status(), StatusCode::BAD_REQUEST);
        let bad_dbml_json: serde_json::Value =
            serde_json::from_slice(&bad_dbml.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(bad_dbml_json["category"], "dbml");

        // 3. GET /api/sources/formats returns all 10 source formats.
        let fmts_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sources/formats")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fmts_res.status(), StatusCode::OK);
        let fmts_json: serde_json::Value =
            serde_json::from_slice(&fmts_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(fmts_json.as_array().unwrap().len(), 10);

        // 4. POST /api/sources/convert with JSON wrapper { format, input }.
        let convert_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "format": "sql_ddl",
                            "input": "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(convert_res.status(), StatusCode::OK);
        let convert_json: serde_json::Value =
            serde_json::from_slice(&convert_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(convert_json["format"], "sql_ddl");
        assert_eq!(convert_json["language"], "mermaid");
        assert!(
            convert_json["source"]
                .as_str()
                .unwrap()
                .contains("erDiagram")
        );

        // 5. POST /api/sources/convert?format=json&render=svg accepts raw JSON directly as input.
        let render_source_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert?format=json&render=svg")
                    .body(Body::from(r#"{"service":"billing","ports":[8080,8443]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(render_source_res.status(), StatusCode::OK);
        assert_eq!(
            render_source_res
                .headers()
                .get(header::CONTENT_TYPE)
                .unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let rendered_svg = render_source_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(rendered_svg.starts_with(b"<svg"));
    }
}
