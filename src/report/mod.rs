pub mod layout;
pub mod parser;
pub mod pdf;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use axum::body::Bytes;
use charts_rs::RenderLimits;
use krilla_usvg::fontdb;
use parking_lot::RwLock;
use serde_json::Value;

use crate::controller::{FormatType, encode_svg_owned};
use crate::error::HttpError;
use crate::normalize::NormalizeEnv;

use layout::{
    TALL_CARD_WIDTH, render_a4_page_svgs, render_embedded_chart_and_table_blocks,
    render_tall_card_svg, resolve_report_font_family,
};
use parser::parse_report_markdown;
use pdf::compose_pdf_from_page_svgs;

#[derive(Debug, Clone)]
pub struct ReportRenderRequest<'a> {
    pub markdown: &'a str,
    pub title: Option<&'a str>,
    pub theme: Option<&'a str>,
    pub font_family: Option<&'a str>,
    pub format: FormatType,
    pub quality: u8,
    pub scale: f32,
    pub repair: bool,
    pub watermark_text: Option<&'a str>,
    pub footer_text: Option<&'a str>,
}

pub struct ReportRenderResult {
    pub bytes: Bytes,
    pub applied_fixes: usize,
    pub auto_font: Option<String>,
    pub page_count: usize,
}

type FontBuffer = Arc<dyn AsRef<[u8]> + Send + Sync>;

static REPORT_FONT_BUFFERS: OnceLock<RwLock<Vec<FontBuffer>>> = OnceLock::new();
static REPORT_FONT_DB: OnceLock<RwLock<Arc<fontdb::Database>>> = OnceLock::new();

fn build_db_from_buffers(buffers: &[FontBuffer]) -> Arc<fontdb::Database> {
    let mut db = fontdb::Database::new();
    for buf in buffers {
        db.load_font_source(fontdb::Source::Binary(Arc::clone(buf)));
    }
    Arc::new(db)
}

fn font_buffers_store() -> &'static RwLock<Vec<FontBuffer>> {
    REPORT_FONT_BUFFERS.get_or_init(|| RwLock::new(vec![Arc::new(charts_rs::DEFAULT_FONT_DATA)]))
}

pub fn report_fontdb() -> Arc<fontdb::Database> {
    let cell = REPORT_FONT_DB.get_or_init(|| {
        let buffers = font_buffers_store().read();
        RwLock::new(build_db_from_buffers(&buffers))
    });
    Arc::clone(&cell.read())
}

/// Register the same external font files loaded via `CHARTS_FONT_PATH` into the PDF `fontdb`.
pub fn register_font_files(font_files: &[PathBuf]) {
    if font_files.is_empty() {
        return;
    }
    let mut loaded_any = false;
    {
        let mut buffers = font_buffers_store().write();
        for path in font_files {
            if let Ok(data) = fs::read(path)
                && !data.is_empty()
            {
                buffers.push(Arc::new(data));
                loaded_any = true;
            }
        }
        if loaded_any && let Some(db_lock) = REPORT_FONT_DB.get() {
            *db_lock.write() = build_db_from_buffers(&buffers);
        }
    }
}

pub fn render_markdown_report(
    req: &ReportRenderRequest<'_>,
    limits: &RenderLimits,
    norm_env: &NormalizeEnv,
) -> Result<ReportRenderResult, HttpError> {
    norm_env.scope(|| {
        crate::maps::init_builtin_maps();
        let blocks = parse_report_markdown(req.markdown)?;
        let (font_family, prose_auto_font) = resolve_report_font_family(
            req.font_family,
            req.markdown,
            req.title,
            req.footer_text,
            norm_env,
        );

        let embed_width = if matches!(req.format, FormatType::Pdf) {
            layout::A4_WIDTH_PT - 80.0
        } else {
            TALL_CARD_WIDTH - 72.0
        };

        let embed_res = render_embedded_chart_and_table_blocks(
            &blocks,
            embed_width,
            req.theme,
            Some(font_family.as_str()),
            req.repair,
            limits,
            norm_env,
        )?;
        let graphics = embed_res.graphics;
        let applied_fixes = embed_res.applied_fixes;
        let auto_font = prose_auto_font.or(embed_res.auto_font);

        if matches!(req.format, FormatType::Pdf) {
            let page_svgs = render_a4_page_svgs(
                &blocks,
                &graphics,
                req.title,
                req.theme,
                &font_family,
                req.watermark_text,
                req.footer_text,
            )?;
            let page_count = page_svgs.len();
            let pdf_bytes = compose_pdf_from_page_svgs(&page_svgs, report_fontdb())?;
            Ok(ReportRenderResult {
                bytes: Bytes::from(pdf_bytes),
                applied_fixes,
                auto_font,
                page_count,
            })
        } else {
            let tall_svg = render_tall_card_svg(
                &blocks,
                &graphics,
                req.title,
                req.theme,
                &font_family,
                req.watermark_text,
                req.footer_text,
            );
            let bytes = encode_svg_owned(tall_svg, req.format, req.quality, req.scale, limits)?;
            Ok(ReportRenderResult {
                bytes,
                applied_fixes,
                auto_font,
                page_count: 1,
            })
        }
    })
}

pub fn render_markdown_report_from_value(
    value: &Value,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
    watermark_text: Option<&str>,
    norm_env: &NormalizeEnv,
) -> Result<ReportRenderResult, HttpError> {
    let markdown = value
        .get("markdown")
        .and_then(Value::as_str)
        .ok_or_else(|| HttpError {
            message: "stored markdown_report is missing `markdown` field".to_string(),
            category: "report".to_string(),
            code: "invalid_report_payload".to_string(),
            status: 400,
            extra: None,
        })?;
    let title = value.get("title").and_then(Value::as_str);
    let theme = value.get("theme").and_then(Value::as_str);
    let font_family = value.get("font_family").and_then(Value::as_str);
    let footer_text = value.get("footer_text").and_then(Value::as_str);
    let repair = value
        .get("repair")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| norm_env.config().default_repair);

    render_markdown_report(
        &ReportRenderRequest {
            markdown,
            title,
            theme,
            font_family,
            format,
            quality,
            scale,
            repair,
            watermark_text,
            footer_text,
        },
        limits,
        norm_env,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_chart_report_renders_multipage_pdf_and_tall_png_with_watermark_toggle() {
        let md = r#"# Quarterly Operations Report

Revenue and service latency overview **with CJK 中文支持**, *metrics*, and `render_report`.

> [!NOTE]
> All telemetry buckets aggregated deterministically.

```bar
{"width":420,"height":240,"x_axis_data":["Jan","Feb","Mar"],"series_list":[{"name":"Req","data":[120,180,240]}]}
```

| Service | Status | Latency |
| --- | :---: | ---: |
| gateway | OK | 12 ms |
| renderer | OK | 38 ms |

---

## Architecture Flow

```mermaid
flowchart LR
  Client --> Gateway --> Renderer
```

1. Deterministic layout
2. Vector PDF output
"#;

        let limits = crate::config::must_new_render_limits();
        let norm_env = NormalizeEnv::Runtime;

        let free_pdf = render_markdown_report(
            &ReportRenderRequest {
                markdown: md,
                title: Some("Ops Report 2026"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Pdf,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: Some("vicanso"),
                footer_text: None,
            },
            &limits,
            &norm_env,
        )
        .unwrap();
        assert!(free_pdf.page_count >= 2);
        assert!(free_pdf.bytes.starts_with(b"%PDF-"));

        let pro_pdf = render_markdown_report(
            &ReportRenderRequest {
                markdown: md,
                title: Some("Ops Report 2026"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Pdf,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: None,
                footer_text: Some("Generated by Acme Ops"),
            },
            &limits,
            &norm_env,
        )
        .unwrap();
        assert!(pro_pdf.page_count >= 2);
        assert!(pro_pdf.bytes.starts_with(b"%PDF-"));
        assert_ne!(free_pdf.bytes, pro_pdf.bytes);

        let free_svg = render_markdown_report(
            &ReportRenderRequest {
                markdown: md,
                title: Some("Ops Report 2026"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Svg,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: Some("vicanso"),
                footer_text: None,
            },
            &limits,
            &norm_env,
        )
        .unwrap();
        let svg_str = std::string::String::from_utf8(free_svg.bytes.to_vec()).unwrap();
        assert!(svg_str.contains("class=\"charts-wm\""));
        assert!(svg_str.contains("id=\"rep_c0\""));
        assert!(svg_str.contains("id=\"rep_c1\""));
        assert!(svg_str.contains("id=\"rep_c2\""));

        let fixed_cjk_env = NormalizeEnv::Fixed {
            config: crate::config::ChartsConfig::default(),
            loaded_fonts: vec!["Roboto".to_string(), "Noto Sans SC".to_string()],
        };
        let pro_svg_footer = render_markdown_report(
            &ReportRenderRequest {
                markdown: "# ASCII Title\n\nBody text.",
                title: Some("ASCII Report"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Svg,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: Some("BrandCN"),
                footer_text: Some("内部日报 · Acme"),
            },
            &limits,
            &fixed_cjk_env,
        )
        .unwrap();
        let pro_svg_str = std::string::String::from_utf8(pro_svg_footer.bytes.to_vec()).unwrap();
        assert!(pro_svg_str.contains("内部日报 · Acme"));
        assert!(pro_svg_str.contains("class=\"charts-wm\""));
        assert_eq!(pro_svg_footer.auto_font.as_deref(), Some("Noto Sans SC"));

        let free_png = render_markdown_report(
            &ReportRenderRequest {
                markdown: md,
                title: Some("Ops Report 2026"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Png,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: Some("vicanso"),
                footer_text: None,
            },
            &limits,
            &norm_env,
        )
        .unwrap();
        let pro_png = render_markdown_report(
            &ReportRenderRequest {
                markdown: md,
                title: Some("Ops Report 2026"),
                theme: Some("light"),
                font_family: None,
                format: FormatType::Png,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: None,
                footer_text: Some("Generated by Acme Ops"),
            },
            &limits,
            &norm_env,
        )
        .unwrap();
        assert!(free_png.bytes.starts_with(b"\x89PNG"));
        assert!(pro_png.bytes.starts_with(b"\x89PNG"));
        assert_ne!(free_png.bytes, pro_png.bytes);
    }

    #[test]
    fn report_enforces_max_pdf_pages_limit() {
        let mut md = String::new();
        for i in 0..=layout::MAX_REPORT_PDF_PAGES {
            if i > 0 {
                md.push_str("\n---\n\n");
            }
            md.push_str(&format!("## Page {}\n\nBody text.\n", i + 1));
        }
        let limits = crate::config::must_new_render_limits();
        let err = render_markdown_report(
            &ReportRenderRequest {
                markdown: &md,
                title: None,
                theme: None,
                font_family: None,
                format: FormatType::Pdf,
                quality: 0,
                scale: 1.0,
                repair: true,
                watermark_text: None,
                footer_text: None,
            },
            &limits,
            &NormalizeEnv::Runtime,
        )
        .err()
        .expect("exceeding max PDF pages must fail");
        assert_eq!(err.code, "limit_exceeded");
    }
}
