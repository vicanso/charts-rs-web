use std::collections::HashSet;

use charts_rs::RenderLimits;
use serde_json::{Map, Value, json};

use crate::controller::normalize_chart_type;
use crate::error::HttpError;
use crate::normalize::{
    NormalizeEnv, is_cjk_char, normalize_chart_value_env, normalize_diagram_input_env,
    resolve_cjk_font, str_contains_cjk,
};

use super::parser::{AlertKind, ChartBlockKind, InlineSpan, ReportBlock, TableAlign};

pub const A4_WIDTH_PT: f32 = 595.28;
pub const A4_HEIGHT_PT: f32 = 841.89;
pub const TALL_CARD_WIDTH: f32 = 800.0;
pub const MAX_REPORT_PDF_PAGES: usize = 32;

const PDF_MARGIN_X: f32 = 40.0;
const PDF_TOP_MARGIN: f32 = 34.0;
const PDF_BOTTOM_MARGIN: f32 = 42.0;
const CARD_MARGIN_X: f32 = 36.0;
const CARD_TOP_MARGIN: f32 = 32.0;
const CARD_BOTTOM_MARGIN: f32 = 44.0;

#[derive(Debug, Clone)]
pub struct ReportThemePalette {
    pub background: String,
    pub surface: String,
    pub code_bg: String,
    pub code_inline_bg: String,
    pub border: String,
    pub heading: String,
    pub body: String,
    pub muted: String,
    pub accent: String,
}

fn color_to_hex(c: charts_rs::Color) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

pub fn resolve_report_theme(theme_name: Option<&str>) -> ReportThemePalette {
    let raw = theme_name.unwrap_or("light").trim();
    let name = if raw.is_empty() { "light" } else { raw };
    let theme = charts_rs::get_theme(name);
    let accent = theme
        .series
        .colors
        .first()
        .copied()
        .map(color_to_hex)
        .unwrap_or_else(|| "#2563EB".to_string());

    if theme.is_light {
        let bg = if theme.background_color.a > 0 {
            color_to_hex(theme.background_color)
        } else {
            "#FFFFFF".to_string()
        };
        ReportThemePalette {
            background: bg,
            surface: "#F8FAFC".to_string(),
            code_bg: "#F1F5F9".to_string(),
            code_inline_bg: "#E2E8F0".to_string(),
            border: "#CBD5E1".to_string(),
            heading: "#0F172A".to_string(),
            body: "#1E293B".to_string(),
            muted: "#64748B".to_string(),
            accent,
        }
    } else {
        let bg = if theme.background_color.a > 0 {
            color_to_hex(theme.background_color)
        } else {
            "#0F172A".to_string()
        };
        ReportThemePalette {
            background: bg,
            surface: "#1E293B".to_string(),
            code_bg: "#1E293B".to_string(),
            code_inline_bg: "#334155".to_string(),
            border: "#475569".to_string(),
            heading: "#F8FAFC".to_string(),
            body: "#E2E8F0".to_string(),
            muted: "#94A3B8".to_string(),
            accent,
        }
    }
}

fn alert_accent_color(kind: AlertKind) -> (&'static str, &'static str) {
    match kind {
        AlertKind::Note => ("#2563EB", "#EFF6FF"),
        AlertKind::Tip => ("#059669", "#ECFDF5"),
        AlertKind::Important => ("#7C3AED", "#F5F3FF"),
        AlertKind::Warning => ("#D97706", "#FFFBEB"),
        AlertKind::Caution => ("#DC2626", "#FEF2F2"),
    }
}

fn alert_dark_bg(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Note => "#172554",
        AlertKind::Tip => "#064E3B",
        AlertKind::Important => "#2E1065",
        AlertKind::Warning => "#451A03",
        AlertKind::Caution => "#450A0A",
    }
}

pub fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn parse_svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut offset = 0usize;
    while let Some(pos) = tag[offset..].find(name) {
        let start = offset + pos;
        let after = start + name.len();
        let boundary = start > 0
            && (bytes[start - 1].is_ascii_whitespace()
                || bytes[start - 1] == b'"'
                || bytes[start - 1] == b'\'');
        if boundary {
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

fn parse_svg_len(raw: &str) -> Option<f32> {
    let trimmed = raw.trim().strip_suffix("px").unwrap_or(raw.trim()).trim();
    let val = trimmed.parse::<f32>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val)
}

pub fn extract_svg_view_box(svg: &str) -> (f32, f32, f32, f32) {
    let Some(start) = svg.find("<svg") else {
        return (0.0, 0.0, 600.0, 400.0);
    };
    let Some(rel_end) = svg[start..].find('>') else {
        return (0.0, 0.0, 600.0, 400.0);
    };
    let open_tag = &svg[start..start + rel_end + 1];
    if let Some(vb) = parse_svg_attr(open_tag, "viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() == 4 && nums[2] > 0.0 && nums[3] > 0.0 {
            return (nums[0], nums[1], nums[2], nums[3]);
        }
    }
    let w = parse_svg_attr(open_tag, "width")
        .and_then(parse_svg_len)
        .unwrap_or(600.0);
    let h = parse_svg_attr(open_tag, "height")
        .and_then(parse_svg_len)
        .unwrap_or(400.0);
    (0.0, 0.0, w, h)
}

fn collect_svg_ids(inner: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut ordered = Vec::new();
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while let Some(pos) = inner[i..].find("id=") {
        let start = i + pos;
        let preceded_ok = start == 0
            || bytes[start - 1].is_ascii_whitespace()
            || bytes[start - 1] == b'"'
            || bytes[start - 1] == b'\'';
        let after_eq = &inner[start + 3..];
        if preceded_ok
            && let Some(quote) = after_eq.chars().next().filter(|&c| c == '"' || c == '\'')
        {
            let rest = &after_eq[1..];
            if let Some(end) = rest.find(quote) {
                let id_val = &rest[..end];
                if !id_val.is_empty() && seen.insert(id_val.to_string()) {
                    ordered.push(id_val.to_string());
                }
                i = start + 4 + end + 1;
                continue;
            }
        }
        i = start + 3;
    }
    // Replace longest IDs first so prefix IDs don't partially match shorter suffixes.
    ordered.sort_by_key(|s| std::cmp::Reverse(s.len()));
    ordered
}

fn scope_css_block(css: &str, scope_id: &str) -> String {
    let mut out = String::with_capacity(css.len() + 64);
    let mut depth = 0usize;
    let mut pos = 0usize;
    let bytes = css.as_bytes();
    let mut stmt_start = 0usize;

    while pos < bytes.len() {
        let b = bytes[pos];
        if b == b'{' {
            if depth == 0 {
                let selector_raw = css[stmt_start..pos].trim();
                if selector_raw.starts_with('@') {
                    out.push_str(selector_raw);
                    out.push('{');
                } else {
                    let scoped: Vec<String> = selector_raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|sel| {
                            if sel == "svg" || sel == ":root" {
                                format!("#{scope_id}")
                            } else if let Some(rest) = sel.strip_prefix("svg ") {
                                format!("#{scope_id} {rest}")
                            } else {
                                format!("#{scope_id} {sel}")
                            }
                        })
                        .collect();
                    out.push_str(&scoped.join(","));
                    out.push('{');
                }
            } else {
                out.push_str(&css[stmt_start..=pos]);
            }
            depth += 1;
            pos += 1;
            stmt_start = pos;
        } else if b == b'}' {
            out.push_str(&css[stmt_start..=pos]);
            depth = depth.saturating_sub(1);
            pos += 1;
            stmt_start = pos;
        } else {
            pos += 1;
        }
    }
    if stmt_start < css.len() {
        out.push_str(&css[stmt_start..]);
    }
    out
}

fn rewrite_style_tags(svg_inner: &str, scope_id: &str) -> String {
    let mut out = String::with_capacity(svg_inner.len() + 64);
    let mut pos = 0usize;
    while let Some(rel_start) = svg_inner[pos..].find("<style") {
        let tag_start = pos + rel_start;
        out.push_str(&svg_inner[pos..tag_start]);
        let Some(rel_gt) = svg_inner[tag_start..].find('>') else {
            out.push_str(&svg_inner[tag_start..]);
            return out;
        };
        let open_end = tag_start + rel_gt + 1;
        let Some(rel_close) = svg_inner[open_end..].find("</style>") else {
            out.push_str(&svg_inner[tag_start..]);
            return out;
        };
        let close_start = open_end + rel_close;
        out.push_str(&svg_inner[tag_start..open_end]);
        out.push_str(&scope_css_block(
            &svg_inner[open_end..close_start],
            scope_id,
        ));
        out.push_str("</style>");
        pos = close_start + "</style>".len();
    }
    out.push_str(&svg_inner[pos..]);
    out
}

/// Rewrite IDs, `url(#...)` / `href="#..."` references, and `<style>` selectors into `scope_id`,
/// wrapping the SVG in a positioned nested `<svg>` viewport so multiple charts never collide.
pub fn isolate_embedded_svg(
    raw_svg: &str,
    scope_id: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> String {
    let (vx, vy, vw, vh) = extract_svg_view_box(raw_svg);
    let Some(svg_start) = raw_svg.find("<svg") else {
        return String::new();
    };
    let Some(rel_open_end) = raw_svg[svg_start..].find('>') else {
        return String::new();
    };
    let open_tag = &raw_svg[svg_start..svg_start + rel_open_end + 1];
    let inner_start = svg_start + rel_open_end + 1;
    let inner_end = raw_svg.rfind("</svg>").unwrap_or(raw_svg.len());
    let mut inner = raw_svg[inner_start..inner_end].to_string();

    for id in collect_svg_ids(&inner) {
        let scoped = format!("{scope_id}_{id}");
        for quote in ['"', '\''] {
            let id_from = format!("id={quote}{id}{quote}");
            let id_to = format!("id={quote}{scoped}{quote}");
            inner = inner.replace(&id_from, &id_to);

            let href_from = format!("href={quote}#{id}{quote}");
            let href_to = format!("href={quote}#{scoped}{quote}");
            inner = inner.replace(&href_from, &href_to);

            let lbl_from = format!("aria-labelledby={quote}{id}{quote}");
            let lbl_to = format!("aria-labelledby={quote}{scoped}{quote}");
            inner = inner.replace(&lbl_from, &lbl_to);
        }
        inner = inner.replace(&format!("url(#{id})"), &format!("url(#{scoped})"));
    }

    if inner.contains("<style") {
        inner = rewrite_style_tags(&inner, scope_id);
    }

    let font_attr = parse_svg_attr(open_tag, "font-family")
        .map(|f| format!(" font-family=\"{}\"", xml_escape(f)))
        .unwrap_or_default();

    format!(
        "<svg id=\"{scope_id}\" x=\"{x:.2}\" y=\"{y:.2}\" width=\"{w:.2}\" height=\"{h:.2}\" viewBox=\"{vx:.2} {vy:.2} {vw:.2} {vh:.2}\" overflow=\"hidden\"{font_attr}>{inner}</svg>"
    )
}

pub struct EmbeddedGraphicsResult {
    pub graphics: Vec<Option<RenderedGraphic>>,
    pub applied_fixes: usize,
    pub auto_font: Option<String>,
}

pub fn render_embedded_chart_and_table_blocks(
    blocks: &[ReportBlock],
    target_content_width: f32,
    report_theme: Option<&str>,
    report_font: Option<&str>,
    repair: bool,
    limits: &RenderLimits,
    norm_env: &NormalizeEnv,
) -> Result<EmbeddedGraphicsResult, HttpError> {
    let mut graphics: Vec<Option<RenderedGraphic>> = Vec::with_capacity(blocks.len());
    let mut total_fixes = 0usize;
    let mut first_auto_font: Option<String> = None;

    for block in blocks {
        match block {
            ReportBlock::ChartBlock {
                line,
                kind,
                content,
                preferred_type,
            } => {
                let (svg, fixes, auto_font) = render_chart_block(
                    *line,
                    kind,
                    content,
                    preferred_type.as_deref(),
                    report_theme,
                    report_font,
                    repair,
                    limits,
                    norm_env,
                )?;
                total_fixes += fixes;
                if first_auto_font.is_none() {
                    first_auto_font = auto_font;
                }
                let (_, _, vw, vh) = extract_svg_view_box(&svg);
                graphics.push(Some(RenderedGraphic {
                    svg,
                    natural_w: vw,
                    natural_h: vh,
                }));
            }
            ReportBlock::Table {
                headers,
                rows,
                aligns,
            } => {
                let (svg, fixes, auto_font) = render_table_block(
                    headers,
                    rows,
                    aligns,
                    target_content_width,
                    report_theme,
                    report_font,
                    repair,
                    limits,
                    norm_env,
                )?;
                total_fixes += fixes;
                if first_auto_font.is_none() {
                    first_auto_font = auto_font;
                }
                let (_, _, vw, vh) = extract_svg_view_box(&svg);
                graphics.push(Some(RenderedGraphic {
                    svg,
                    natural_w: vw,
                    natural_h: vh,
                }));
            }
            _ => graphics.push(None),
        }
    }

    Ok(EmbeddedGraphicsResult {
        graphics,
        applied_fixes: total_fixes,
        auto_font: first_auto_font,
    })
}

#[derive(Debug, Clone)]
pub struct RenderedGraphic {
    pub svg: String,
    pub natural_w: f32,
    pub natural_h: f32,
}

fn inject_inherited_options(
    obj: &mut Map<String, Value>,
    report_theme: Option<&str>,
    report_font: Option<&str>,
) {
    if let Some(theme) = report_theme.map(str::trim).filter(|s| !s.is_empty()) {
        let has_theme = obj
            .get("theme")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
            || obj.get("theme").is_some_and(Value::is_object);
        if !has_theme {
            obj.insert("theme".to_string(), Value::String(theme.to_string()));
        }
    }
    if let Some(font) = report_font.map(str::trim).filter(|s| !s.is_empty()) {
        let has_font = obj
            .get("font_family")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
            || obj
                .get("theme")
                .and_then(|t| t.get("font_family"))
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
        if !has_font {
            obj.insert("font_family".to_string(), Value::String(font.to_string()));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_chart_block(
    line: usize,
    kind: &ChartBlockKind,
    content: &str,
    preferred_type: Option<&str>,
    report_theme: Option<&str>,
    report_font: Option<&str>,
    repair: bool,
    limits: &RenderLimits,
    norm_env: &NormalizeEnv,
) -> Result<(String, usize, Option<String>), HttpError> {
    match kind {
        ChartBlockKind::ChartJson => {
            let mut value: Value = serde_json::from_str(content).map_err(|err| HttpError {
                message: format!("line {line}: invalid chart JSON block: {err}"),
                category: "report".to_string(),
                code: "invalid_chart_json".to_string(),
                status: 400,
                extra: None,
            })?;
            let obj = value.as_object_mut().ok_or_else(|| HttpError {
                message: format!("line {line}: chart JSON block must be a JSON object"),
                category: "report".to_string(),
                code: "invalid_chart_json".to_string(),
                status: 400,
                extra: None,
            })?;
            if let Some(pt) = preferred_type
                && !obj.contains_key("type")
            {
                obj.insert("type".to_string(), Value::String(pt.to_string()));
            }
            inject_inherited_options(obj, report_theme, report_font);
            let chart_type = value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let canonical = normalize_chart_type(&chart_type);
            let (target_type, target_value) = crate::controller::resolve_render_target(
                canonical, &value, limits,
            )
            .map_err(|mut err| {
                err.message = format!("line {line}: {}", err.message);
                err
            })?;
            let mut normalized = target_value.into_owned();
            let report = normalize_chart_value_env(
                target_type,
                &mut normalized,
                limits,
                Some(repair),
                norm_env,
            )?;
            let issues =
                charts_rs::validate_chart_json_with_limits(target_type, &normalized, limits)?;
            if !issues.is_empty() {
                return Err(HttpError {
                    message: format!("line {line}: {}: {}", issues[0].path, issues[0].message),
                    category: "report".to_string(),
                    code: "validation_failed".to_string(),
                    status: 400,
                    extra: Some(
                        issues
                            .into_iter()
                            .map(|i| format!("{}: {}", i.path, i.message))
                            .collect(),
                    ),
                });
            }
            let svg =
                charts_rs::render_chart_from_value_with_limits(target_type, &normalized, limits)
                    .map_err(|err| HttpError {
                        message: format!("line {line}: {err}"),
                        category: "report".to_string(),
                        code: "render_failed".to_string(),
                        status: 400,
                        extra: None,
                    })?;
            Ok((svg, report.applied_fix_count(), report.auto_font))
        }
        ChartBlockKind::Diagram(lang_str) => {
            let lang = charts_rs::DiagramLanguage::parse(lang_str).ok_or_else(|| HttpError {
                message: format!("line {line}: unsupported diagram language `{lang_str}`"),
                category: "report".to_string(),
                code: "unsupported_report_syntax".to_string(),
                status: 400,
                extra: None,
            })?;
            let mut opts = Map::new();
            opts.insert("allow_links".to_string(), Value::Bool(false));
            inject_inherited_options(&mut opts, report_theme, report_font);
            let (repaired_source, report, issues) = normalize_diagram_input_env(
                lang,
                content,
                &mut opts,
                limits,
                Some(repair),
                norm_env,
            );
            let errors: Vec<String> = issues
                .iter()
                .filter(|issue| issue.severity == charts_rs::DiagramSeverity::Error)
                .map(|issue| match issue.line {
                    Some(l) => format!("line {}: {}", line + l, issue.message),
                    None => format!("line {line}: {}", issue.message),
                })
                .collect();
            if !errors.is_empty() {
                return Err(HttpError {
                    message: errors[0].clone(),
                    category: "report".to_string(),
                    code: "validation_failed".to_string(),
                    status: 400,
                    extra: Some(errors),
                });
            }
            opts.insert("source".to_string(), Value::String(repaired_source));
            let val = Value::Object(opts);
            let svg = charts_rs::render_chart_from_value_with_limits(lang.as_str(), &val, limits)
                .map_err(|err| HttpError {
                message: format!("line {line}: {err}"),
                category: "report".to_string(),
                code: "render_failed".to_string(),
                status: 400,
                extra: None,
            })?;
            Ok((svg, report.applied_fix_count(), report.auto_font))
        }
        ChartBlockKind::Source(src_slug) => {
            let src_fmt = charts_rs::SourceFormat::parse(src_slug).ok_or_else(|| HttpError {
                message: format!("line {line}: unsupported source format `{src_slug}`"),
                category: "report".to_string(),
                code: "unsupported_report_syntax".to_string(),
                status: 400,
                extra: None,
            })?;
            let converted = charts_rs::convert_source_with_limits(src_fmt, content, limits)
                .map_err(|err| HttpError {
                    message: format!("line {line}: {err}"),
                    category: "report".to_string(),
                    code: "validation_failed".to_string(),
                    status: 400,
                    extra: None,
                })?;
            let mut opts = Map::new();
            opts.insert(
                "type".to_string(),
                Value::String(converted.language.as_str().to_string()),
            );
            opts.insert("source".to_string(), Value::String(converted.source));
            opts.insert("allow_links".to_string(), Value::Bool(false));
            inject_inherited_options(&mut opts, report_theme, report_font);
            let mut val = Value::Object(opts);
            let report = normalize_chart_value_env(
                converted.language.as_str(),
                &mut val,
                limits,
                Some(repair),
                norm_env,
            )?;
            let svg = charts_rs::render_chart_from_value_with_limits(
                converted.language.as_str(),
                &val,
                limits,
            )
            .map_err(|err| HttpError {
                message: format!("line {line}: {err}"),
                category: "report".to_string(),
                code: "render_failed".to_string(),
                status: 400,
                extra: None,
            })?;
            Ok((svg, report.applied_fix_count(), report.auto_font))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table_block(
    headers: &[String],
    rows: &[Vec<String>],
    aligns: &[TableAlign],
    width: f32,
    report_theme: Option<&str>,
    report_font: Option<&str>,
    repair: bool,
    limits: &RenderLimits,
    norm_env: &NormalizeEnv,
) -> Result<(String, usize, Option<String>), HttpError> {
    let mut table_rows = Vec::with_capacity(1 + rows.len());
    table_rows.push(headers.to_vec());
    for r in rows {
        table_rows.push(r.clone());
    }
    let align_strs: Vec<&str> = aligns.iter().map(TableAlign::as_str).collect();
    let col_count = headers.len().max(1);
    let span = 1.0 / (col_count as f32);
    let spans: Vec<f32> = vec![span; col_count];
    let mut obj = Map::new();
    obj.insert("type".to_string(), json!("table"));
    obj.insert("width".to_string(), json!(width));
    obj.insert("spans".to_string(), json!(spans));
    obj.insert("text_aligns".to_string(), json!(align_strs));
    obj.insert("header_font_weight".to_string(), json!("bold"));
    obj.insert("outlined".to_string(), json!(false));
    obj.insert("data".to_string(), json!(table_rows));
    inject_inherited_options(&mut obj, report_theme, report_font);
    let mut val = Value::Object(obj);
    let report = normalize_chart_value_env("table", &mut val, limits, Some(repair), norm_env)?;
    let svg = charts_rs::render_chart_from_value_with_limits("table", &val, limits)?;
    Ok((svg, report.applied_fix_count(), report.auto_font))
}

#[derive(Debug, Clone)]
enum SpanStyle {
    Normal,
    Bold,
    Italic,
    Code,
}

#[derive(Debug, Clone)]
struct PositionedSpan {
    text: String,
    style: SpanStyle,
    x_offset: f32,
    width: f32,
}

#[derive(Debug, Clone)]
struct WrappedLine {
    spans: Vec<PositionedSpan>,
    height: f32,
}

fn measure_piece_width(font_family: &str, font_size: f32, text: &str) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut cjk_count = 0usize;
    let mut ascii_count = 0usize;
    for ch in text.chars() {
        if is_cjk_char(ch) {
            cjk_count += 1;
        } else {
            ascii_count += 1;
        }
    }
    let approx = (cjk_count as f32) * font_size * 1.02 + (ascii_count as f32) * font_size * 0.56;
    let measured = charts_rs::measure_text_width_family(font_family, font_size, text)
        .map(|b| b.width())
        .unwrap_or(approx);
    if cjk_count > 0 {
        measured.max(approx * 0.92)
    } else {
        measured.max(font_size * 0.25 * (text.chars().count().min(1) as f32))
    }
}

fn tokenize_for_wrapping(text: &str) -> Vec<(String, bool)> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push((std::mem::take(&mut cur), false));
            }
            tokens.push((" ".to_string(), true));
        } else if is_cjk_char(ch) {
            if !cur.is_empty() {
                tokens.push((std::mem::take(&mut cur), false));
            }
            tokens.push((ch.to_string(), false));
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push((cur, false));
    }
    tokens
}

fn wrap_inline_spans(
    spans: &[InlineSpan],
    max_width: f32,
    font_family: &str,
    font_size: f32,
    line_height: f32,
) -> Vec<WrappedLine> {
    let mut lines = Vec::new();
    let mut cur_spans: Vec<PositionedSpan> = Vec::new();
    let mut cur_x = 0.0f32;

    let flush_line =
        |cur_spans: &mut Vec<PositionedSpan>, cur_x: &mut f32, lines: &mut Vec<WrappedLine>| {
            if cur_spans.is_empty() {
                return;
            }
            lines.push(WrappedLine {
                spans: std::mem::take(cur_spans),
                height: line_height,
            });
            *cur_x = 0.0;
        };

    for span in spans {
        let (raw, style) = match span {
            InlineSpan::Text(t) => (t.as_str(), SpanStyle::Normal),
            InlineSpan::Bold(t) => (t.as_str(), SpanStyle::Bold),
            InlineSpan::Italic(t) => (t.as_str(), SpanStyle::Italic),
            InlineSpan::Code(t) => (t.as_str(), SpanStyle::Code),
        };
        let eff_family = if matches!(style, SpanStyle::Code) {
            "monospace"
        } else {
            font_family
        };
        let eff_size = if matches!(style, SpanStyle::Code) {
            (font_size * 0.92).max(8.0)
        } else {
            font_size
        };

        for (tok, is_ws) in tokenize_for_wrapping(raw) {
            if is_ws && cur_spans.is_empty() {
                continue;
            }
            let pad = if matches!(style, SpanStyle::Code) && !is_ws {
                6.0
            } else {
                0.0
            };
            let w = measure_piece_width(eff_family, eff_size, &tok) + pad;
            if cur_x > 0.0 && cur_x + w > max_width && !is_ws {
                flush_line(&mut cur_spans, &mut cur_x, &mut lines);
            }
            // Split super-long ASCII words without spaces cleanly across lines.
            if cur_x == 0.0 && w > max_width && !is_ws && tok.chars().count() > 1 {
                let mut chunk = String::new();
                for ch in tok.chars() {
                    let mut cand = chunk.clone();
                    cand.push(ch);
                    if measure_piece_width(eff_family, eff_size, &cand) + pad > max_width
                        && !chunk.is_empty()
                    {
                        let cw = measure_piece_width(eff_family, eff_size, &chunk) + pad;
                        cur_spans.push(PositionedSpan {
                            text: std::mem::take(&mut chunk),
                            style: style.clone(),
                            x_offset: 0.0,
                            width: cw,
                        });
                        flush_line(&mut cur_spans, &mut cur_x, &mut lines);
                    }
                    chunk.push(ch);
                }
                if !chunk.is_empty() {
                    let cw = measure_piece_width(eff_family, eff_size, &chunk) + pad;
                    cur_spans.push(PositionedSpan {
                        text: chunk,
                        style: style.clone(),
                        x_offset: 0.0,
                        width: cw,
                    });
                    cur_x += cw;
                }
                continue;
            }

            if let Some(last) = cur_spans.last_mut()
                && std::mem::discriminant(&last.style) == std::mem::discriminant(&style)
            {
                last.text.push_str(&tok);
                last.width += w;
                cur_x += w;
            } else {
                cur_spans.push(PositionedSpan {
                    text: tok,
                    style: style.clone(),
                    x_offset: cur_x,
                    width: w,
                });
                cur_x += w;
            }
        }
    }

    flush_line(&mut cur_spans, &mut cur_x, &mut lines);
    if lines.is_empty() {
        lines.push(WrappedLine {
            spans: vec![],
            height: line_height,
        });
    }
    lines
}

#[derive(Debug, Clone)]
enum LayoutItem {
    Heading {
        level: u8,
        lines: Vec<WrappedLine>,
        height: f32,
        gap_after: f32,
    },
    Paragraph {
        lines: Vec<WrappedLine>,
        height: f32,
        gap_after: f32,
    },
    List {
        items: Vec<(String, Vec<WrappedLine>)>,
        height: f32,
        gap_after: f32,
    },
    Quote {
        alert: Option<AlertKind>,
        lines: Vec<Vec<WrappedLine>>,
        height: f32,
        gap_after: f32,
    },
    Code {
        lang: Option<String>,
        lines: Vec<String>,
        height: f32,
        gap_after: f32,
    },
    Chart {
        scope_id: String,
        svg: String,
        width: f32,
        height: f32,
        gap_after: f32,
    },
    Rule {
        height: f32,
        gap_after: f32,
    },
    PageBreak,
}

impl LayoutItem {
    fn total_height(&self) -> f32 {
        match self {
            Self::Heading {
                height, gap_after, ..
            }
            | Self::Paragraph {
                height, gap_after, ..
            }
            | Self::List {
                height, gap_after, ..
            }
            | Self::Quote {
                height, gap_after, ..
            }
            | Self::Code {
                height, gap_after, ..
            }
            | Self::Chart {
                height, gap_after, ..
            }
            | Self::Rule {
                height, gap_after, ..
            } => *height + *gap_after,
            Self::PageBreak => 0.0,
        }
    }

    fn min_keep_with_heading(&self) -> f32 {
        match self {
            Self::Paragraph { lines, .. } => lines.iter().take(2).map(|l| l.height).sum(),
            Self::List { items, .. } => items
                .first()
                .map(|(_, ls)| ls.iter().take(2).map(|l| l.height).sum())
                .unwrap_or(20.0),
            _ => self.total_height(),
        }
    }
}

pub fn resolve_report_font_family(
    requested: Option<&str>,
    markdown: &str,
    title: Option<&str>,
    footer_text: Option<&str>,
    norm_env: &NormalizeEnv,
) -> (String, Option<String>) {
    if let Some(explicit) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return (explicit.to_string(), None);
    }
    let has_cjk = str_contains_cjk(markdown)
        || title.is_some_and(str_contains_cjk)
        || footer_text.is_some_and(str_contains_cjk);
    if has_cjk {
        let cfg = norm_env.config();
        let loaded = norm_env.loaded_fonts();
        if let Some(cjk) = resolve_cjk_font(Some(&cfg.default_cjk_font), &loaded) {
            return (cjk.clone(), Some(cjk));
        }
    }
    (charts_rs::DEFAULT_FONT_FAMILY.to_string(), None)
}

#[allow(clippy::too_many_arguments)]
fn build_layout_items(
    blocks: &[ReportBlock],
    graphics: &[Option<RenderedGraphic>],
    content_width: f32,
    max_block_height: Option<f32>,
    font_family: &str,
    base_font_size: f32,
) -> Vec<LayoutItem> {
    let mut items = Vec::with_capacity(blocks.len());
    let mut chart_idx = 0usize;
    let body_lh = base_font_size * 1.48;

    for (idx, block) in blocks.iter().enumerate() {
        match block {
            ReportBlock::PageBreak => items.push(LayoutItem::PageBreak),
            ReportBlock::HorizontalRule => items.push(LayoutItem::Rule {
                height: 8.0,
                gap_after: 10.0,
            }),
            ReportBlock::Heading { level, spans } => {
                let fs = match *level {
                    1 => base_font_size * 1.68,
                    2 => base_font_size * 1.35,
                    _ => base_font_size * 1.15,
                };
                let lh = fs * 1.35;
                let lines = wrap_inline_spans(spans, content_width, font_family, fs, lh);
                let h = lines.iter().map(|l| l.height).sum::<f32>()
                    + if *level == 1 { 6.0 } else { 2.0 };
                items.push(LayoutItem::Heading {
                    level: *level,
                    lines,
                    height: h,
                    gap_after: 8.0,
                });
            }
            ReportBlock::Paragraph(spans) => {
                let lines =
                    wrap_inline_spans(spans, content_width, font_family, base_font_size, body_lh);
                let h = lines.iter().map(|l| l.height).sum::<f32>();
                items.push(LayoutItem::Paragraph {
                    lines,
                    height: h,
                    gap_after: 10.0,
                });
            }
            ReportBlock::BulletList(list_items) => {
                let indent = 18.0;
                let mut out = Vec::with_capacity(list_items.len());
                let mut h = 0.0f32;
                for item in list_items {
                    let lines = wrap_inline_spans(
                        item,
                        (content_width - indent).max(120.0),
                        font_family,
                        base_font_size,
                        body_lh,
                    );
                    h += lines.iter().map(|l| l.height).sum::<f32>() + 3.0;
                    out.push(("•".to_string(), lines));
                }
                items.push(LayoutItem::List {
                    items: out,
                    height: h,
                    gap_after: 10.0,
                });
            }
            ReportBlock::OrderedList(list_items) => {
                let indent = 22.0;
                let mut out = Vec::with_capacity(list_items.len());
                let mut h = 0.0f32;
                for (n, item) in list_items.iter().enumerate() {
                    let lines = wrap_inline_spans(
                        item,
                        (content_width - indent).max(120.0),
                        font_family,
                        base_font_size,
                        body_lh,
                    );
                    h += lines.iter().map(|l| l.height).sum::<f32>() + 3.0;
                    out.push((format!("{}.", n + 1), lines));
                }
                items.push(LayoutItem::List {
                    items: out,
                    height: h,
                    gap_after: 10.0,
                });
            }
            ReportBlock::Blockquote(quote_lines) => {
                let mut wrapped = Vec::with_capacity(quote_lines.len());
                let mut h = 16.0;
                for line_spans in quote_lines {
                    let ls = wrap_inline_spans(
                        line_spans,
                        (content_width - 24.0).max(120.0),
                        font_family,
                        base_font_size,
                        body_lh,
                    );
                    h += ls.iter().map(|l| l.height).sum::<f32>();
                    wrapped.push(ls);
                }
                items.push(LayoutItem::Quote {
                    alert: None,
                    lines: wrapped,
                    height: h,
                    gap_after: 10.0,
                });
            }
            ReportBlock::Alert {
                kind,
                lines: alert_lines,
            } => {
                let mut wrapped = Vec::with_capacity(alert_lines.len());
                let mut h = 20.0 + body_lh;
                for line_spans in alert_lines {
                    let ls = wrap_inline_spans(
                        line_spans,
                        (content_width - 28.0).max(120.0),
                        font_family,
                        base_font_size,
                        body_lh,
                    );
                    h += ls.iter().map(|l| l.height).sum::<f32>();
                    wrapped.push(ls);
                }
                items.push(LayoutItem::Quote {
                    alert: Some(*kind),
                    lines: wrapped,
                    height: h,
                    gap_after: 12.0,
                });
            }
            ReportBlock::CodeBlock { lang, code } => {
                let code_fs = (base_font_size * 0.88).max(8.5);
                let code_lh = code_fs * 1.42;
                let max_chars =
                    (((content_width - 24.0) / (code_fs * 0.58)).floor() as usize).max(20);
                let mut wrapped_lines = Vec::new();
                for raw_line in code.lines() {
                    if raw_line.is_empty() {
                        wrapped_lines.push(String::new());
                        continue;
                    }
                    let mut cur = String::new();
                    for ch in raw_line.chars() {
                        cur.push(ch);
                        if cur.chars().count() >= max_chars {
                            wrapped_lines.push(std::mem::take(&mut cur));
                        }
                    }
                    if !cur.is_empty() {
                        wrapped_lines.push(cur);
                    }
                }
                if wrapped_lines.is_empty() {
                    wrapped_lines.push(String::new());
                }
                let header_h = if lang.is_some() { 16.0 } else { 0.0 };
                let h = 16.0 + header_h + (wrapped_lines.len() as f32) * code_lh;
                items.push(LayoutItem::Code {
                    lang: lang.clone(),
                    lines: wrapped_lines,
                    height: h,
                    gap_after: 12.0,
                });
            }
            ReportBlock::ChartBlock { .. } | ReportBlock::Table { .. } => {
                if let Some(Some(g)) = graphics.get(idx) {
                    let mut w = g.natural_w.max(1.0);
                    let mut h = g.natural_h.max(1.0);
                    if w > content_width {
                        let ratio = content_width / w;
                        w = content_width;
                        h *= ratio;
                    }
                    if let Some(max_h) = max_block_height
                        && h > max_h
                    {
                        let ratio = max_h / h;
                        h = max_h;
                        w *= ratio;
                    }
                    let scope_id = format!("rep_c{chart_idx}");
                    chart_idx += 1;
                    items.push(LayoutItem::Chart {
                        scope_id,
                        svg: g.svg.clone(),
                        width: w,
                        height: h,
                        gap_after: 14.0,
                    });
                }
            }
        }
    }

    items
}

#[derive(Clone, Copy)]
struct DrawCtx<'a> {
    font_family: &'a str,
    base_font_size: f32,
    is_light: bool,
    palette: &'a ReportThemePalette,
}

#[derive(Clone, Copy)]
struct TextRenderStyle<'a> {
    font_size: f32,
    color: &'a str,
    force_bold: bool,
}

fn render_wrapped_lines(
    out: &mut String,
    lines: &[WrappedLine],
    start_x: f32,
    mut y: f32,
    ctx: DrawCtx<'_>,
    style: TextRenderStyle<'_>,
) -> f32 {
    let font_size = style.font_size;
    let color = style.color;
    let force_bold = style.force_bold;
    for line in lines {
        let baseline = y + font_size * 0.92;
        for span in &line.spans {
            let sx = start_x + span.x_offset;
            match span.style {
                SpanStyle::Code => {
                    let code_fs = (font_size * 0.92).max(8.0);
                    out.push_str(&format!(
                        "<rect x=\"{sx:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"3\" ry=\"3\" fill=\"{}\"/>",
                        y + 1.0,
                        span.width,
                        font_size + 3.0,
                        ctx.palette.code_inline_bg,
                    ));
                    out.push_str(&format!(
                        "<text x=\"{:.2}\" y=\"{baseline:.2}\" font-family=\"monospace\" font-size=\"{code_fs:.1}\" fill=\"{color}\">{}</text>",
                        sx + 3.0,
                        xml_escape(&span.text),
                    ));
                }
                SpanStyle::Bold => {
                    out.push_str(&format!(
                        "<text x=\"{sx:.2}\" y=\"{baseline:.2}\" font-family=\"{}\" font-size=\"{font_size:.1}\" font-weight=\"bold\" fill=\"{color}\">{}</text>",
                        xml_escape(ctx.font_family),
                        xml_escape(&span.text),
                    ));
                }
                SpanStyle::Italic => {
                    let fw = if force_bold {
                        " font-weight=\"bold\""
                    } else {
                        ""
                    };
                    out.push_str(&format!(
                        "<text x=\"{sx:.2}\" y=\"{baseline:.2}\" font-family=\"{}\" font-size=\"{font_size:.1}\" font-style=\"italic\"{fw} fill=\"{color}\">{}</text>",
                        xml_escape(ctx.font_family),
                        xml_escape(&span.text),
                    ));
                }
                SpanStyle::Normal => {
                    let fw = if force_bold {
                        " font-weight=\"bold\""
                    } else {
                        ""
                    };
                    out.push_str(&format!(
                        "<text x=\"{sx:.2}\" y=\"{baseline:.2}\" font-family=\"{}\" font-size=\"{font_size:.1}\"{fw} fill=\"{color}\">{}</text>",
                        xml_escape(ctx.font_family),
                        xml_escape(&span.text),
                    ));
                }
            }
        }
        y += line.height;
    }
    y
}

fn draw_layout_item(
    out: &mut String,
    item: &LayoutItem,
    x: f32,
    y: f32,
    content_width: f32,
    ctx: DrawCtx<'_>,
) {
    let font_family = ctx.font_family;
    let base_font_size = ctx.base_font_size;
    let is_light = ctx.is_light;
    let palette = ctx.palette;
    match item {
        LayoutItem::Heading { level, lines, .. } => {
            let fs = match *level {
                1 => base_font_size * 1.68,
                2 => base_font_size * 1.35,
                _ => base_font_size * 1.15,
            };
            let end_y = render_wrapped_lines(
                out,
                lines,
                x,
                y,
                ctx,
                TextRenderStyle {
                    font_size: fs,
                    color: &palette.heading,
                    force_bold: true,
                },
            );
            if *level == 1 {
                out.push_str(&format!(
                    "<line x1=\"{x:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"1\"/>",
                    end_y + 2.0,
                    x + content_width,
                    end_y + 2.0,
                    palette.border,
                ));
            }
        }
        LayoutItem::Paragraph { lines, .. } => {
            render_wrapped_lines(
                out,
                lines,
                x,
                y,
                ctx,
                TextRenderStyle {
                    font_size: base_font_size,
                    color: &palette.body,
                    force_bold: false,
                },
            );
        }
        LayoutItem::List { items, .. } => {
            let mut cy = y;
            for (marker, lines) in items {
                let indent = if marker == "•" { 18.0 } else { 22.0 };
                let baseline = cy + base_font_size * 0.92;
                out.push_str(&format!(
                    "<text x=\"{:.2}\" y=\"{baseline:.2}\" font-family=\"{}\" font-size=\"{base_font_size:.1}\" font-weight=\"bold\" fill=\"{}\">{}</text>",
                    x + 2.0,
                    xml_escape(font_family),
                    palette.accent,
                    xml_escape(marker),
                ));
                cy = render_wrapped_lines(
                    out,
                    lines,
                    x + indent,
                    cy,
                    ctx,
                    TextRenderStyle {
                        font_size: base_font_size,
                        color: &palette.body,
                        force_bold: false,
                    },
                );
                cy += 3.0;
            }
        }
        LayoutItem::Quote {
            alert,
            lines,
            height,
            ..
        } => {
            let (bar_color, bg_color) = match alert {
                Some(kind) => {
                    let (fg, light_bg) = alert_accent_color(*kind);
                    (
                        fg,
                        if is_light {
                            light_bg
                        } else {
                            alert_dark_bg(*kind)
                        },
                    )
                }
                None => (palette.border.as_str(), palette.surface.as_str()),
            };
            out.push_str(&format!(
                "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{content_width:.2}\" height=\"{height:.2}\" rx=\"4\" ry=\"4\" fill=\"{bg_color}\"/>"
            ));
            out.push_str(&format!(
                "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"4\" height=\"{height:.2}\" rx=\"2\" ry=\"2\" fill=\"{bar_color}\"/>"
            ));
            let mut cy = y + 8.0;
            if let Some(kind) = alert {
                out.push_str(&format!(
                    "<text x=\"{:.2}\" y=\"{:.2}\" font-family=\"{}\" font-size=\"{base_font_size:.1}\" font-weight=\"bold\" fill=\"{bar_color}\">{}</text>",
                    x + 14.0,
                    cy + base_font_size * 0.92,
                    xml_escape(font_family),
                    kind.label(),
                ));
                cy += base_font_size * 1.48;
            }
            for line_group in lines {
                cy = render_wrapped_lines(
                    out,
                    line_group,
                    x + 14.0,
                    cy,
                    ctx,
                    TextRenderStyle {
                        font_size: base_font_size,
                        color: &palette.body,
                        force_bold: false,
                    },
                );
            }
        }
        LayoutItem::Code {
            lang,
            lines,
            height,
            ..
        } => {
            let code_fs = (base_font_size * 0.88).max(8.5);
            let code_lh = code_fs * 1.42;
            out.push_str(&format!(
                "<rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{content_width:.2}\" height=\"{height:.2}\" rx=\"4\" ry=\"4\" fill=\"{}\" stroke=\"{}\" stroke-width=\"0.75\"/>",
                palette.code_bg, palette.border,
            ));
            let mut cy = y + 8.0;
            if let Some(l) = lang {
                out.push_str(&format!(
                    "<text x=\"{:.2}\" y=\"{:.2}\" font-family=\"monospace\" font-size=\"{:.1}\" fill=\"{}\">{}</text>",
                    x + 10.0,
                    cy + 9.0,
                    (code_fs * 0.9).max(8.0),
                    palette.muted,
                    xml_escape(l),
                ));
                cy += 16.0;
            }
            for line in lines {
                out.push_str(&format!(
                    "<text x=\"{:.2}\" y=\"{:.2}\" font-family=\"monospace\" font-size=\"{code_fs:.1}\" fill=\"{}\">{}</text>",
                    x + 10.0,
                    cy + code_fs * 0.92,
                    palette.body,
                    xml_escape(line),
                ));
                cy += code_lh;
            }
        }
        LayoutItem::Chart {
            scope_id,
            svg,
            width,
            height,
            ..
        } => {
            let chart_x = x + ((content_width - *width) / 2.0).max(0.0);
            out.push_str(&isolate_embedded_svg(
                svg, scope_id, chart_x, y, *width, *height,
            ));
        }
        LayoutItem::Rule { .. } => {
            out.push_str(&format!(
                "<line x1=\"{x:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"1\"/>",
                y + 4.0,
                x + content_width,
                y + 4.0,
                palette.border,
            ));
        }
        LayoutItem::PageBreak => {}
    }
}

/// Paginate layout items across A4 pages (`595.28 x 841.89 pt`), returning one SVG per page.
#[allow(clippy::too_many_arguments)]
pub fn render_a4_page_svgs(
    blocks: &[ReportBlock],
    graphics: &[Option<RenderedGraphic>],
    title: Option<&str>,
    theme_name: Option<&str>,
    font_family: &str,
    watermark_text: Option<&str>,
    footer_text: Option<&str>,
) -> Result<Vec<String>, HttpError> {
    let raw_theme = theme_name.unwrap_or("light").trim();
    let is_light = charts_rs::get_theme(if raw_theme.is_empty() {
        "light"
    } else {
        raw_theme
    })
    .is_light;
    let palette = resolve_report_theme(theme_name);
    let content_width = A4_WIDTH_PT - PDF_MARGIN_X * 2.0;
    let header_h = if title.is_some_and(|t| !t.trim().is_empty()) {
        26.0
    } else {
        0.0
    };
    let content_top = PDF_TOP_MARGIN + header_h;
    let content_bottom = A4_HEIGHT_PT - PDF_BOTTOM_MARGIN;
    let page_capacity = content_bottom - content_top;
    let base_fs = 10.5_f32;

    let items = build_layout_items(
        blocks,
        graphics,
        content_width,
        Some(page_capacity - 16.0),
        font_family,
        base_fs,
    );

    let mut pages: Vec<Vec<(usize, f32)>> = vec![Vec::new()];
    let mut cur_y = content_top;

    for i in 0..items.len() {
        let item = &items[i];
        if matches!(item, LayoutItem::PageBreak) {
            if !pages.last().is_none_or(Vec::is_empty) {
                pages.push(Vec::new());
                cur_y = content_top;
                if pages.len() > MAX_REPORT_PDF_PAGES {
                    return Err(HttpError {
                        message: format!(
                            "Markdown report exceeds max PDF page limit ({MAX_REPORT_PDF_PAGES})"
                        ),
                        category: "report".to_string(),
                        code: "limit_exceeded".to_string(),
                        status: 400,
                        extra: None,
                    });
                }
            }
            continue;
        }

        let needed = if let LayoutItem::Heading { .. } = item {
            let next_keep = items[i + 1..]
                .iter()
                .find(|it| !matches!(it, LayoutItem::PageBreak))
                .map(LayoutItem::min_keep_with_heading)
                .unwrap_or(0.0);
            item.total_height() + next_keep
        } else {
            item.total_height()
        };

        if cur_y + needed > content_bottom && !pages.last().is_none_or(Vec::is_empty) {
            pages.push(Vec::new());
            cur_y = content_top;
            if pages.len() > MAX_REPORT_PDF_PAGES {
                return Err(HttpError {
                    message: format!(
                        "Markdown report exceeds max PDF page limit ({MAX_REPORT_PDF_PAGES})"
                    ),
                    category: "report".to_string(),
                    code: "limit_exceeded".to_string(),
                    status: 400,
                    extra: None,
                });
            }
        }

        pages.last_mut().unwrap().push((i, cur_y));
        cur_y += item.total_height();
    }

    if pages.len() > 1 && pages.last().is_some_and(Vec::is_empty) {
        pages.pop();
    }
    let total_pages = pages.len();
    let mut svgs = Vec::with_capacity(total_pages);

    for (page_idx, entries) in pages.into_iter().enumerate() {
        let mut svg = String::with_capacity(8192);
        svg.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{A4_WIDTH_PT:.2}\" height=\"{A4_HEIGHT_PT:.2}\" viewBox=\"0 0 {A4_WIDTH_PT:.2} {A4_HEIGHT_PT:.2}\">"
        ));
        svg.push_str(&format!(
            "<rect x=\"0\" y=\"0\" width=\"{A4_WIDTH_PT:.2}\" height=\"{A4_HEIGHT_PT:.2}\" fill=\"{}\"/>",
            palette.background
        ));
        if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
            svg.push_str(&format!(
                "<text x=\"{PDF_MARGIN_X:.2}\" y=\"{:.2}\" font-family=\"{}\" font-size=\"9\" fill=\"{}\">{}</text>",
                PDF_TOP_MARGIN + 10.0,
                xml_escape(font_family),
                palette.muted,
                xml_escape(t),
            ));
            svg.push_str(&format!(
                "<line x1=\"{PDF_MARGIN_X:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"0.75\"/>",
                PDF_TOP_MARGIN + 16.0,
                A4_WIDTH_PT - PDF_MARGIN_X,
                PDF_TOP_MARGIN + 16.0,
                palette.border,
            ));
        }

        for (item_idx, y) in entries {
            draw_layout_item(
                &mut svg,
                &items[item_idx],
                PDF_MARGIN_X,
                y,
                content_width,
                DrawCtx {
                    font_family,
                    base_font_size: base_fs,
                    is_light,
                    palette: &palette,
                },
            );
        }

        // Footer rule + page counter (`1 / N`), leaving bottom-right clear for watermark badge.
        let footer_y = A4_HEIGHT_PT - 20.0;
        svg.push_str(&format!(
            "<line x1=\"{PDF_MARGIN_X:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"0.6\"/>",
            footer_y - 12.0,
            A4_WIDTH_PT - PDF_MARGIN_X,
            footer_y - 12.0,
            palette.border,
        ));
        let footer_label = match footer_text.map(str::trim).filter(|s| !s.is_empty()) {
            Some(ft) => format!("{} / {total_pages}  ·  {}", page_idx + 1, xml_escape(ft)),
            None => format!("{} / {total_pages}", page_idx + 1),
        };
        svg.push_str(&format!(
            "<text x=\"{PDF_MARGIN_X:.2}\" y=\"{footer_y:.2}\" font-family=\"{}\" font-size=\"9\" fill=\"{}\">{footer_label}</text>",
            xml_escape(font_family),
            palette.muted,
        ));
        svg.push_str("</svg>");

        if let Some(wm) = watermark_text {
            svg = crate::watermark::apply_watermark(&svg, wm);
        }
        svgs.push(svg);
    }

    Ok(svgs)
}

/// Compose all blocks into one continuous tall SVG card (for `svg` / `png` / `webp` / `jpeg` / `avif`).
#[allow(clippy::too_many_arguments)]
pub fn render_tall_card_svg(
    blocks: &[ReportBlock],
    graphics: &[Option<RenderedGraphic>],
    title: Option<&str>,
    theme_name: Option<&str>,
    font_family: &str,
    watermark_text: Option<&str>,
    footer_text: Option<&str>,
) -> String {
    let raw_theme = theme_name.unwrap_or("light").trim();
    let is_light = charts_rs::get_theme(if raw_theme.is_empty() {
        "light"
    } else {
        raw_theme
    })
    .is_light;
    let palette = resolve_report_theme(theme_name);
    let content_width = TALL_CARD_WIDTH - CARD_MARGIN_X * 2.0;
    let base_fs = 13.0_f32;
    let items = build_layout_items(blocks, graphics, content_width, None, font_family, base_fs);

    let mut cur_y = CARD_TOP_MARGIN;
    let has_title = title.is_some_and(|t| !t.trim().is_empty());
    if has_title {
        cur_y += 30.0;
    }

    let mut positioned = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        match item {
            LayoutItem::PageBreak => {
                positioned.push((idx, cur_y, true));
                cur_y += 22.0;
            }
            _ => {
                positioned.push((idx, cur_y, false));
                cur_y += item.total_height();
            }
        }
    }

    let clean_footer = footer_text.map(str::trim).filter(|s| !s.is_empty());
    let footer_top_y = if clean_footer.is_some() {
        let y = cur_y + 8.0;
        cur_y += 28.0;
        Some(y)
    } else {
        None
    };

    let total_height = (cur_y + CARD_BOTTOM_MARGIN).max(200.0);
    let mut svg = String::with_capacity(16384);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{TALL_CARD_WIDTH:.2}\" height=\"{total_height:.2}\" viewBox=\"0 0 {TALL_CARD_WIDTH:.2} {total_height:.2}\">"
    ));
    svg.push_str(&format!(
        "<rect x=\"0\" y=\"0\" width=\"{TALL_CARD_WIDTH:.2}\" height=\"{total_height:.2}\" fill=\"{}\"/>",
        palette.background
    ));

    if let Some(t) = title.map(str::trim).filter(|s| !s.is_empty()) {
        svg.push_str(&format!(
            "<text x=\"{CARD_MARGIN_X:.2}\" y=\"{:.2}\" font-family=\"{}\" font-size=\"11\" font-weight=\"bold\" fill=\"{}\">{}</text>",
            CARD_TOP_MARGIN + 11.0,
            xml_escape(font_family),
            palette.muted,
            xml_escape(t),
        ));
        svg.push_str(&format!(
            "<line x1=\"{CARD_MARGIN_X:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"1\"/>",
            CARD_TOP_MARGIN + 19.0,
            TALL_CARD_WIDTH - CARD_MARGIN_X,
            CARD_TOP_MARGIN + 19.0,
            palette.border,
        ));
    }

    for (idx, y, is_page_break) in positioned {
        if is_page_break {
            svg.push_str(&format!(
                "<line x1=\"{CARD_MARGIN_X:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" stroke=\"{}\" stroke-width=\"1\" stroke-dasharray=\"6,4\"/>",
                y + 10.0,
                TALL_CARD_WIDTH - CARD_MARGIN_X,
                y + 10.0,
                palette.border,
            ));
        } else {
            draw_layout_item(
                &mut svg,
                &items[idx],
                CARD_MARGIN_X,
                y,
                content_width,
                DrawCtx {
                    font_family,
                    base_font_size: base_fs,
                    is_light,
                    palette: &palette,
                },
            );
        }
    }

    if let (Some(ft), Some(fy)) = (clean_footer, footer_top_y) {
        svg.push_str(&format!(
            "<line x1=\"{CARD_MARGIN_X:.2}\" y1=\"{fy:.2}\" x2=\"{:.2}\" y2=\"{fy:.2}\" stroke=\"{}\" stroke-width=\"0.8\"/>",
            TALL_CARD_WIDTH - CARD_MARGIN_X,
            palette.border,
        ));
        svg.push_str(&format!(
            "<text x=\"{CARD_MARGIN_X:.2}\" y=\"{:.2}\" font-family=\"{}\" font-size=\"10.5\" fill=\"{}\">{}</text>",
            fy + 16.0,
            xml_escape(font_family),
            palette.muted,
            xml_escape(ft),
        ));
    }

    svg.push_str("</svg>");
    if let Some(wm) = watermark_text {
        svg = crate::watermark::apply_watermark(&svg, wm);
    }
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolate_embedded_svg_scopes_defs_clip_paths_and_style_rules() {
        let svg_a = r#"<svg width="200" height="100" viewBox="0 0 200 100"><style>.box { fill: #FF0000; }</style><defs><clipPath id="c"><rect width="100" height="100"/></clipPath></defs><g clip-path="url(#c)"><rect class="box" width="100" height="100"/></g></svg>"#;
        let svg_b = r#"<svg width="200" height="100" viewBox="0 0 200 100"><style>.box { fill: #0000FF; }</style><defs><clipPath id="c"><rect width="50" height="50"/></clipPath></defs><g clip-path="url(#c)"><rect class="box" width="100" height="100"/></g></svg>"#;

        let iso_a = isolate_embedded_svg(svg_a, "rep_c0", 0.0, 0.0, 200.0, 100.0);
        let iso_b = isolate_embedded_svg(svg_b, "rep_c1", 0.0, 120.0, 200.0, 100.0);

        assert!(iso_a.contains("id=\"rep_c0_c\""));
        assert!(iso_a.contains("url(#rep_c0_c)"));
        assert!(iso_a.contains("#rep_c0 .box{"));

        assert!(iso_b.contains("id=\"rep_c1_c\""));
        assert!(iso_b.contains("url(#rep_c1_c)"));
        assert!(iso_b.contains("#rep_c1 .box{"));

        let combined = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"220\" viewBox=\"0 0 200 220\">{iso_a}{iso_b}</svg>"
        );
        let (w, h, rgba) = charts_rs::svg_to_rgba(&combined, None, None).unwrap();
        assert_eq!((w, h), (200, 220));
        // Top-left pixel inside chart A is red; pixel inside chart B (y=130, x=10) is blue (clipped to 50x50).
        let px_a = &rgba[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4];
        assert_eq!(px_a, &[255, 0, 0, 255]);
        let px_b = &rgba[(130 * 200 + 10) * 4..(130 * 200 + 10) * 4 + 4];
        assert_eq!(px_b, &[0, 0, 255, 255]);
    }
}
