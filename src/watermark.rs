use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;

use crate::cache;
use crate::normalize::{loaded_fonts_ordered, resolve_cjk_font, str_contains_cjk};

const MAX_BADGE_CACHE_ENTRIES: usize = 128;

#[derive(Debug, Clone)]
struct CachedBadge {
    width: f32,
    height: f32,
    inner_svg: String,
}

type BadgeMap = HashMap<(u64, String, String, bool), Arc<CachedBadge>>;
type BadgeCache = OnceLock<RwLock<BadgeMap>>;

fn badge_cache() -> &'static RwLock<BadgeMap> {
    static CACHE: BadgeCache = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn parse_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut offset = 0;
    while let Some(pos) = tag[offset..].find(name) {
        let start = offset + pos;
        let after = start + name.len();
        let preceded_by_boundary = start > 0
            && (bytes[start - 1].is_ascii_whitespace()
                || bytes[start - 1] == b'"'
                || bytes[start - 1] == b'\'');
        if preceded_by_boundary {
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

fn parse_svg_view_box(svg: &str) -> Option<(f32, f32, f32, f32)> {
    let start = svg.find("<svg")?;
    let tag_end = svg[start..].find('>')? + start;
    let tag = &svg[start..=tag_end];
    if let Some(vb) = parse_attr(tag, "viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() >= 4
            && nums[0].is_finite()
            && nums[1].is_finite()
            && nums[2].is_finite()
            && nums[2] > 0.0
            && nums[3].is_finite()
            && nums[3] > 0.0
        {
            return Some((nums[0], nums[1], nums[2], nums[3]));
        }
    }
    if let (Some(w_raw), Some(h_raw)) = (parse_attr(tag, "width"), parse_attr(tag, "height"))
        && let (Some(w), Some(h)) = (parse_svg_length(w_raw), parse_svg_length(h_raw))
    {
        return Some((0.0, 0.0, w, h));
    }
    None
}

fn parse_color_luminance(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return None;
    }
    let (r, g, b) = if let Some(hex) = s.strip_prefix('#') {
        match hex.len() {
            3 | 4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                if hex.len() == 4 && u8::from_str_radix(&hex[3..4], 16).ok()? == 0 {
                    return None;
                }
                (r, g, b)
            }
            6 | 8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                if hex.len() == 8 && u8::from_str_radix(&hex[6..8], 16).ok()? == 0 {
                    return None;
                }
                (r, g, b)
            }
            _ => return None,
        }
    } else if let Some(inner) = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("RGB("))
        .and_then(|v| v.strip_suffix(')'))
    {
        let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
        let r = parts.next()??.clamp(0.0, 255.0) as u8;
        let g = parts.next()??.clamp(0.0, 255.0) as u8;
        let b = parts.next()??.clamp(0.0, 255.0) as u8;
        (r, g, b)
    } else if let Some(inner) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("RGBA("))
        .and_then(|v| v.strip_suffix(')'))
    {
        let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
        let r = parts.next()??.clamp(0.0, 255.0) as u8;
        let g = parts.next()??.clamp(0.0, 255.0) as u8;
        let b = parts.next()??.clamp(0.0, 255.0) as u8;
        let a = parts.next()??;
        if a <= 0.1 {
            return None;
        }
        (r, g, b)
    } else if s.eq_ignore_ascii_case("black") {
        (0, 0, 0)
    } else if s.eq_ignore_ascii_case("white") {
        (255, 255, 255)
    } else {
        return None;
    };
    Some((0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) / 255.0)
}

fn detect_dark_background(svg: &str) -> bool {
    let Some(svg_start) = svg.find("<svg") else {
        return false;
    };
    let head = &svg[svg_start..svg.len().min(svg_start + 4096)];
    if let Some(rect_pos) = head.find("<rect")
        && let Some(rect_end) = head[rect_pos..].find('>')
    {
        let rect_tag = &head[rect_pos..=rect_pos + rect_end];
        if let Some(fill_op) = parse_attr(rect_tag, "fill-opacity")
            && fill_op.trim().parse::<f32>().is_ok_and(|o| o <= 0.1)
        {
            return false;
        }
        if let Some(fill) = parse_attr(rect_tag, "fill")
            && let Some(lum) = parse_color_luminance(fill)
        {
            return lum < 0.45;
        }
    }
    false
}

fn extract_path_ds(svg: &str) -> Vec<String> {
    let mut ds = Vec::new();
    let mut offset = 0;
    while let Some(pos) = svg[offset..].find("<path") {
        let tag_start = offset + pos;
        let Some(tag_end) = svg[tag_start..].find('>') else {
            break;
        };
        let tag = &svg[tag_start..=tag_start + tag_end];
        if let Some(d) = parse_attr(tag, "d")
            && !d.is_empty()
        {
            ds.push(d.to_string());
        }
        offset = tag_start + tag_end + 1;
    }
    ds
}

fn build_badge(text: &str, dark_hint: bool) -> CachedBadge {
    let font_size = 10.5_f32;
    let pad_x = 6.0_f32;
    let pad_y = 3.0_f32;

    let loaded = loaded_fonts_ordered();
    let font_family = if str_contains_cjk(text) {
        resolve_cjk_font(None, &loaded)
            .unwrap_or_else(|| charts_rs::DEFAULT_FONT_FAMILY.to_string())
    } else {
        charts_rs::DEFAULT_FONT_FAMILY.to_string()
    };

    let (text_w, text_h) = charts_rs::measure_text_width_family(&font_family, font_size, text)
        .map(|b| (b.width(), b.height()))
        .unwrap_or_else(|_| (text.chars().count() as f32 * font_size * 0.6, font_size));

    let width = (text_w + pad_x * 2.0).max(24.0);
    let height = (text_h.max(font_size) + pad_y * 2.0).max(16.0);

    let mut canvas = charts_rs::Canvas::new(width, height);
    canvas.text_as_paths = true;
    canvas.text(charts_rs::Text {
        text: text.to_string(),
        font_family: Some(font_family),
        font_size: Some(font_size),
        font_weight: Some("500".to_string()),
        x: Some(width / 2.0),
        y: Some(height / 2.0),
        dominant_baseline: Some("central".to_string()),
        text_anchor: Some("middle".to_string()),
        ..Default::default()
    });
    let path_ds = canvas
        .svg()
        .map(|s| extract_path_ds(&s))
        .unwrap_or_default();

    let (pill_fill, pill_op, stroke_fill, stroke_op, fg_fill, fg_op) = if dark_hint {
        ("#F8FAFC", "0.10", "#F8FAFC", "0.18", "#F8FAFC", "0.65")
    } else {
        ("#0F172A", "0.06", "#0F172A", "0.14", "#0F172A", "0.52")
    };

    let mut inner_svg = format!(
        "<rect x=\"0\" y=\"0\" width=\"{width:.1}\" height=\"{height:.1}\" rx=\"4\" ry=\"4\" fill=\"{pill_fill}\" fill-opacity=\"{pill_op}\" stroke=\"{stroke_fill}\" stroke-opacity=\"{stroke_op}\" stroke-width=\"0.75\"/>"
    );
    for d in path_ds {
        inner_svg.push_str(&format!(
            "<path d=\"{d}\" fill=\"{fg_fill}\" fill-opacity=\"{fg_op}\"/>"
        ));
    }

    CachedBadge {
        width,
        height,
        inner_svg,
    }
}

fn get_or_build_badge(text: &str, dark_hint: bool) -> Arc<CachedBadge> {
    let epoch = cache::runtime_epoch();
    let fingerprint = charts_rs::render_fingerprint();
    let key = (epoch, fingerprint, text.to_string(), dark_hint);
    {
        let cache = badge_cache().read();
        if let Some(entry) = cache.get(&key) {
            return entry.clone();
        }
    }

    let badge = Arc::new(build_badge(text, dark_hint));
    let mut cache = badge_cache().write();
    if cache.len() >= MAX_BADGE_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(key, badge.clone());
    badge
}

/// Inject a vector `<path>` watermark badge into the bottom-right corner of `svg`
/// inside `<g class="charts-wm" ...>` (containing only `<rect>` and `<path>` elements).
pub fn apply_watermark(svg: &str, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return svg.to_string();
    }
    let Some(close_pos) = svg.rfind("</svg>") else {
        return svg.to_string();
    };

    let (min_x, min_y, vw, vh) = parse_svg_view_box(svg).unwrap_or((0.0, 0.0, 600.0, 400.0));
    let dark_hint = detect_dark_background(svg);
    let badge = get_or_build_badge(trimmed, dark_hint);

    let scale = ((vw - 8.0) / badge.width)
        .min((vh - 8.0) / badge.height)
        .clamp(0.35, 1.0);
    let margin_x = (vw * 0.015).clamp(4.0, 10.0);
    let margin_y = (vh * 0.015).clamp(4.0, 10.0);
    let tx = min_x + vw - badge.width * scale - margin_x;
    let ty = min_y + vh - badge.height * scale - margin_y;
    let transform = if (scale - 1.0).abs() < 0.01 {
        format!("translate({tx:.1},{ty:.1})")
    } else {
        format!("translate({tx:.1},{ty:.1}) scale({scale:.3})")
    };

    let mut out = String::with_capacity(svg.len() + badge.inner_svg.len() + 96);
    out.push_str(&svg[..close_pos]);
    out.push_str(&format!(
        "<g class=\"charts-wm\" transform=\"{transform}\" pointer-events=\"none\">{}</g>",
        badge.inner_svg
    ));
    out.push_str(&svg[close_pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::{FormatType, encode_svg_owned};
    use charts_rs::RenderLimits;

    #[test]
    fn watermark_uses_vector_path_outlines_without_literal_text_on_light_dark_and_compact_svgs() {
        let limits = RenderLimits::default();
        for (label, opts) in [
            (
                "light",
                serde_json::json!({
                    "width": 320,
                    "height": 200,
                    "x_axis_data": ["A", "B"],
                    "series_list": [{"name": "S", "data": [10, 20]}]
                }),
            ),
            (
                "dark_compact",
                serde_json::json!({
                    "theme": "dark",
                    "compact": true,
                    "width": 160,
                    "height": 100,
                    "x_axis_data": ["A", "B"],
                    "series_list": [{"name": "S", "data": [10, 20]}]
                }),
            ),
            (
                "tiny",
                serde_json::json!({
                    "width": 80,
                    "height": 48,
                    "x_axis_data": ["A", "B"],
                    "series_list": [{"name": "S", "data": [10, 20]}]
                }),
            ),
        ] {
            let raw_svg =
                charts_rs::render_chart_from_value_with_limits("bar", &opts, &limits).unwrap();
            let wm_svg = apply_watermark(&raw_svg, "vicanso");
            assert!(wm_svg.contains("class=\"charts-wm\""), "{label}");
            assert!(!wm_svg.contains(">vicanso<"), "{label}");
            let wm_start = wm_svg.find("class=\"charts-wm\"").unwrap();
            let wm_slice = &wm_svg[wm_start..];
            assert!(wm_slice.contains("<rect "), "{label}");
            assert!(wm_slice.contains("<path d=\""), "{label}");
            assert!(!wm_slice.contains("<text"), "{label}");

            let png = encode_svg_owned(wm_svg.clone(), FormatType::Png, 0, 1.0, &limits).unwrap();
            assert_eq!(&png[..4], b"\x89PNG");
            let pdf = encode_svg_owned(wm_svg, FormatType::Pdf, 0, 1.0, &limits).unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
        }
    }
}
