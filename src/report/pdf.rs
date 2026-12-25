use std::sync::Arc;

use krilla::geom::Size;
use krilla::page::PageSettings;
use krilla::{Document, SerializeSettings};
use krilla_svg::{SurfaceExt, SvgSettings, render_svg_glyph};
use krilla_usvg::fontdb;

use crate::error::HttpError;

use super::layout::{A4_HEIGHT_PT, A4_WIDTH_PT};

/// Compose one or more A4 page SVGs into a deterministic multi-page vector PDF via `krilla`.
pub fn compose_pdf_from_page_svgs(
    page_svgs: &[String],
    fontdb: Arc<fontdb::Database>,
) -> Result<Vec<u8>, HttpError> {
    if page_svgs.is_empty() {
        return Err(HttpError {
            message: "report contains no renderable pages".to_string(),
            category: "report".to_string(),
            code: "render_failed".to_string(),
            status: 400,
            extra: None,
        });
    }

    let page_size = Size::from_wh(A4_WIDTH_PT, A4_HEIGHT_PT).ok_or_else(|| HttpError {
        message: "invalid A4 page dimensions".to_string(),
        category: "report".to_string(),
        code: "render_failed".to_string(),
        status: 500,
        extra: None,
    })?;

    let serialize_settings = SerializeSettings {
        compress_content_streams: true,
        render_svg_glyph_fn: render_svg_glyph,
        ..SerializeSettings::default()
    };
    let mut document = Document::new_with(serialize_settings);

    for (idx, page_svg) in page_svgs.iter().enumerate() {
        let tree = krilla_usvg::Tree::from_str(
            page_svg,
            &krilla_usvg::Options {
                fontdb: Arc::clone(&fontdb),
                ..Default::default()
            },
        )
        .map_err(|err| HttpError {
            message: format!("failed to parse report page {} SVG: {err}", idx + 1),
            category: "report".to_string(),
            code: "render_failed".to_string(),
            status: 500,
            extra: None,
        })?;

        let mut page = document.start_page_with(PageSettings::new(page_size));
        let mut surface = page.surface();
        surface
            .draw_svg(
                &tree,
                page_size,
                SvgSettings {
                    embed_text: true,
                    filter_scale: 4.0,
                },
            )
            .ok_or_else(|| HttpError {
                message: format!("failed to draw report page {} onto PDF surface", idx + 1),
                category: "report".to_string(),
                code: "render_failed".to_string(),
                status: 500,
                extra: None,
            })?;
        surface.finish();
        page.finish();
    }

    document.finish().map_err(|err| HttpError {
        message: format!("failed to finalize multi-page PDF document: {err}"),
        category: "report".to_string(),
        code: "render_failed".to_string(),
        status: 500,
        extra: None,
    })
}
