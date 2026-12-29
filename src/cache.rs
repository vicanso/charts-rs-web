use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use brotli::CompressorWriter;
use flate2::Compression;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::controller::FormatType;

static RUNTIME_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Monotonic epoch incremented whenever server-wide fonts, themes, or GeoJSON maps change.
pub fn runtime_epoch() -> u64 {
    RUNTIME_EPOCH.load(Ordering::Relaxed)
}

/// Advance the global runtime catalog epoch so cached metadata and renders refresh cleanly.
pub fn bump_runtime_epoch() -> u64 {
    RUNTIME_EPOCH.fetch_add(1, Ordering::Relaxed) + 1
}

/// Derive the current UTC year to keep default-year `CalendarChart` renders consistent.
pub fn current_utc_year() -> i32 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let jdn = days + 2_440_588;
    let a = jdn + 32_044;
    let b = (4 * a + 3) / 146_097;
    let c = a - (146_097 * b) / 4;
    let d = (4 * c + 3) / 1_461;
    let e = c - (1_461 * d) / 4;
    let m = (5 * e + 2) / 153;
    (100 * b + d - 4_800 + m / 10) as i32
}

pub type RenderKey = [u8; 32];

fn format_code(format: FormatType) -> u8 {
    match format {
        FormatType::Svg => 1,
        FormatType::Png => 2,
        FormatType::Webp => 3,
        FormatType::Avif => 4,
        FormatType::Jpeg => 5,
        FormatType::Pdf => 6,
    }
}

fn canonical_scale_bits(format: FormatType, scale: f32) -> u32 {
    if matches!(format, FormatType::Svg) {
        1.0_f32.to_bits()
    } else {
        scale.to_bits()
    }
}

/// Content-addressed key for raw HTTP JSON payloads (`GET /api/charts`).
pub fn raw_request_key(
    format: FormatType,
    query_scale: Option<f32>,
    repair: bool,
    preferred_cjk_font: &str,
    watermark_text: Option<&str>,
    raw_body: &[u8],
) -> RenderKey {
    let fingerprint = charts_rs::render_fingerprint();
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:raw:v2");
    hasher.update(runtime_epoch().to_le_bytes());
    hasher.update((fingerprint.len() as u64).to_le_bytes());
    hasher.update(fingerprint.as_bytes());
    hasher.update(current_utc_year().to_le_bytes());
    hasher.update([format_code(format), u8::from(repair)]);
    hasher.update((preferred_cjk_font.len() as u64).to_le_bytes());
    hasher.update(preferred_cjk_font.as_bytes());
    match watermark_text {
        Some(text) => {
            hasher.update([1u8]);
            hasher.update((text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    match query_scale {
        Some(s) if !matches!(format, FormatType::Svg) => {
            hasher.update([1u8]);
            hasher.update(s.to_bits().to_le_bytes());
        }
        _ => {
            hasher.update([0u8]);
        }
    }
    hasher.update(raw_body);
    hasher.finalize().into()
}

/// Content-addressed key for stored short-link previews (`GET /s/{id}`).
#[cfg(test)]
pub fn short_link_key(
    id: &str,
    created_at: i64,
    format: FormatType,
    scale: f32,
    watermark_text: Option<&str>,
) -> RenderKey {
    short_link_key_with_revision(id, created_at, 1, format, scale, watermark_text)
}

/// Content-addressed key for stored short-link previews (`GET /s/{id}`) including monotonic `revision`.
pub fn short_link_key_with_revision(
    id: &str,
    created_at: i64,
    revision: u64,
    format: FormatType,
    scale: f32,
    watermark_text: Option<&str>,
) -> RenderKey {
    let fingerprint = charts_rs::render_fingerprint();
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:short-link:v2");
    hasher.update(runtime_epoch().to_le_bytes());
    hasher.update((fingerprint.len() as u64).to_le_bytes());
    hasher.update(fingerprint.as_bytes());
    hasher.update(current_utc_year().to_le_bytes());
    hasher.update([format_code(format)]);
    hasher.update(canonical_scale_bits(format, scale).to_le_bytes());
    hasher.update(created_at.to_le_bytes());
    hasher.update((id.len() as u64).to_le_bytes());
    hasher.update(id.as_bytes());
    match watermark_text {
        Some(text) => {
            hasher.update([1u8]);
            hasher.update((text.len() as u64).to_le_bytes());
            hasher.update(text.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    if revision > 1 {
        hasher.update(b":rev:");
        hasher.update(revision.to_le_bytes());
    }
    hasher.finalize().into()
}

/// Build an ETag quoted hex header value from a digest slice (truncated to 16 hex chars).
pub fn etag_from_digest(digest: &[u8]) -> HeaderValue {
    let tag = format!("\"{}\"", &hex::encode(digest)[..16.min(digest.len() * 2)]);
    HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("\"0\""))
}

/// Check HTTP `If-None-Match` against a precomputed strong ETag header value.
pub fn matches_if_none_match(req_headers: &HeaderMap, etag: &HeaderValue) -> bool {
    let Some(header_val) = req_headers.get(header::IF_NONE_MATCH) else {
        return false;
    };
    let Ok(raw) = header_val.to_str() else {
        return false;
    };
    let target = etag.as_bytes();
    for item in raw.split(',') {
        let trimmed = item.trim();
        if trimmed == "*" {
            return true;
        }
        let normalized = trimmed
            .strip_prefix("W/")
            .or_else(|| trimmed.strip_prefix("w/"))
            .unwrap_or(trimmed)
            .trim();
        if normalized.as_bytes() == target {
            return true;
        }
    }
    false
}

fn accepts_encoding(req_headers: &HeaderMap, encoding: &str) -> bool {
    let Some(raw) = req_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    for part in raw.split(',') {
        let mut segments = part.trim().split(';');
        let Some(name) = segments.next().map(str::trim) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(encoding) {
            continue;
        }
        let disabled = segments.any(|param| {
            param
                .trim()
                .strip_prefix("q=")
                .and_then(|q| q.trim().parse::<f32>().ok())
                .is_some_and(|q| q <= 0.0)
        });
        if !disabled {
            return true;
        }
    }
    false
}

/// Immutable static or metadata HTTP response holding identity, pre-compressed `br`/`gzip`, and `ETag`.
#[derive(Clone)]
pub struct CachedHttpPayload {
    pub identity: Bytes,
    pub gzip: Bytes,
    pub br: Bytes,
    pub compressible: bool,
    pub etag: HeaderValue,
    pub content_type: HeaderValue,
    pub cache_control: HeaderValue,
}

impl CachedHttpPayload {
    pub fn new(
        identity: Bytes,
        content_type: HeaderValue,
        cache_control: HeaderValue,
        compress: bool,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(&identity);
        let digest: [u8; 32] = hasher.finalize().into();
        let etag_hex = hex::encode(digest);
        let tag = format!("\"{:x}-{}\"", identity.len(), &etag_hex[..8]);
        let etag =
            HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("\"0\""));
        Self::with_etag(identity, etag, content_type, cache_control, compress)
    }

    pub fn with_etag(
        identity: Bytes,
        etag: HeaderValue,
        content_type: HeaderValue,
        cache_control: HeaderValue,
        compress: bool,
    ) -> Self {
        let (gzip, br) = if compress && identity.len() >= 256 {
            let gzip_bytes = {
                let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
                if encoder.write_all(&identity).is_ok()
                    && let Ok(out) = encoder.finish()
                    && out.len() < identity.len()
                {
                    Bytes::from(out)
                } else {
                    Bytes::new()
                }
            };
            let br_bytes = {
                let mut encoder = CompressorWriter::new(Vec::new(), 4096, 5, 22);
                if encoder.write_all(&identity).is_ok() && encoder.flush().is_ok() {
                    let out = encoder.into_inner();
                    if out.len() < identity.len() {
                        Bytes::from(out)
                    } else {
                        Bytes::new()
                    }
                } else {
                    Bytes::new()
                }
            };
            (gzip_bytes, br_bytes)
        } else {
            (Bytes::new(), Bytes::new())
        };

        Self {
            identity,
            gzip,
            br,
            compressible: compress,
            etag,
            content_type,
            cache_control,
        }
    }

    /// Build an HTTP response respecting `If-None-Match` (`304`) and `Accept-Encoding` (`br`/`gzip`).
    pub fn to_response(&self, req_headers: &HeaderMap) -> Response {
        if matches_if_none_match(req_headers, &self.etag) {
            return if self.compressible {
                (
                    StatusCode::NOT_MODIFIED,
                    [
                        (header::ETAG, self.etag.clone()),
                        (header::CACHE_CONTROL, self.cache_control.clone()),
                        (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                    ],
                )
                    .into_response()
            } else {
                (
                    StatusCode::NOT_MODIFIED,
                    [
                        (header::ETAG, self.etag.clone()),
                        (header::CACHE_CONTROL, self.cache_control.clone()),
                    ],
                )
                    .into_response()
            };
        }

        if !self.br.is_empty() && accepts_encoding(req_headers, "br") {
            return (
                [
                    (header::CONTENT_TYPE, self.content_type.clone()),
                    (header::CACHE_CONTROL, self.cache_control.clone()),
                    (header::ETAG, self.etag.clone()),
                    (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                    (header::CONTENT_ENCODING, HeaderValue::from_static("br")),
                ],
                self.br.clone(),
            )
                .into_response();
        }

        if !self.gzip.is_empty() && accepts_encoding(req_headers, "gzip") {
            return (
                [
                    (header::CONTENT_TYPE, self.content_type.clone()),
                    (header::CACHE_CONTROL, self.cache_control.clone()),
                    (header::ETAG, self.etag.clone()),
                    (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                    (header::CONTENT_ENCODING, HeaderValue::from_static("gzip")),
                ],
                self.gzip.clone(),
            )
                .into_response();
        }

        if self.compressible {
            (
                [
                    (header::CONTENT_TYPE, self.content_type.clone()),
                    (header::CACHE_CONTROL, self.cache_control.clone()),
                    (header::ETAG, self.etag.clone()),
                    (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                ],
                self.identity.clone(),
            )
                .into_response()
        } else {
            (
                [
                    (header::CONTENT_TYPE, self.content_type.clone()),
                    (header::CACHE_CONTROL, self.cache_control.clone()),
                    (header::ETAG, self.etag.clone()),
                ],
                self.identity.clone(),
            )
                .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_keys_and_etags_are_deterministic_and_svg_ignores_scale() {
        let svg_a = raw_request_key(FormatType::Svg, None, true, "", Some("vicanso"), b"sample");
        let svg_b = raw_request_key(
            FormatType::Svg,
            Some(2.0),
            true,
            "",
            Some("vicanso"),
            b"sample",
        );
        assert_eq!(etag_from_digest(&svg_a), etag_from_digest(&svg_b));

        let svg_no_watermark = raw_request_key(FormatType::Svg, None, true, "", None, b"sample");
        assert_ne!(
            etag_from_digest(&svg_a),
            etag_from_digest(&svg_no_watermark)
        );

        let svg_custom_watermark =
            raw_request_key(FormatType::Svg, None, true, "", Some("acme"), b"sample");
        assert_ne!(
            etag_from_digest(&svg_a),
            etag_from_digest(&svg_custom_watermark)
        );

        let svg_no_repair =
            raw_request_key(FormatType::Svg, None, false, "", Some("vicanso"), b"sample");
        assert_ne!(etag_from_digest(&svg_a), etag_from_digest(&svg_no_repair));

        let svg_cjk_font = raw_request_key(
            FormatType::Svg,
            None,
            true,
            "Noto Sans SC",
            Some("vicanso"),
            b"sample",
        );
        assert_ne!(etag_from_digest(&svg_a), etag_from_digest(&svg_cjk_font));

        let png_1x = raw_request_key(
            FormatType::Png,
            Some(1.0),
            true,
            "",
            Some("vicanso"),
            b"sample",
        );
        let png_2x = raw_request_key(
            FormatType::Png,
            Some(2.0),
            true,
            "",
            Some("vicanso"),
            b"sample",
        );
        assert_ne!(etag_from_digest(&png_1x), etag_from_digest(&png_2x));

        let link_svg_1x = short_link_key(
            "abc123",
            1_700_000_000,
            FormatType::Svg,
            1.0,
            Some("vicanso"),
        );
        let link_svg_2x = short_link_key(
            "abc123",
            1_700_000_000,
            FormatType::Svg,
            2.0,
            Some("vicanso"),
        );
        assert_eq!(
            etag_from_digest(&link_svg_1x),
            etag_from_digest(&link_svg_2x)
        );
        let link_svg_pro = short_link_key("abc123", 1_700_000_000, FormatType::Svg, 1.0, None);
        assert_ne!(
            etag_from_digest(&link_svg_1x),
            etag_from_digest(&link_svg_pro)
        );

        let link_png_1x = short_link_key(
            "abc123",
            1_700_000_000,
            FormatType::Png,
            1.0,
            Some("vicanso"),
        );
        let link_png_2x = short_link_key(
            "abc123",
            1_700_000_000,
            FormatType::Png,
            2.0,
            Some("vicanso"),
        );
        assert_ne!(
            etag_from_digest(&link_png_1x),
            etag_from_digest(&link_png_2x)
        );

        let pdf_1x = raw_request_key(
            FormatType::Pdf,
            Some(1.0),
            true,
            "",
            Some("vicanso"),
            b"sample",
        );
        let pdf_2x = raw_request_key(
            FormatType::Pdf,
            Some(2.0),
            true,
            "",
            Some("vicanso"),
            b"sample",
        );
        assert_ne!(etag_from_digest(&pdf_1x), etag_from_digest(&svg_a));
        assert_ne!(etag_from_digest(&pdf_1x), etag_from_digest(&png_1x));
        assert_ne!(etag_from_digest(&pdf_1x), etag_from_digest(&pdf_2x));

        let link_pdf_1x = short_link_key("abc123", 1_700_000_000, FormatType::Pdf, 1.0, None);
        let link_pdf_2x = short_link_key("abc123", 1_700_000_000, FormatType::Pdf, 2.0, None);
        assert_ne!(
            etag_from_digest(&link_pdf_1x),
            etag_from_digest(&link_pdf_2x)
        );
        let link_pdf_rev1 =
            short_link_key_with_revision("abc123", 1_700_000_000, 1, FormatType::Pdf, 1.0, None);
        let link_pdf_rev2 =
            short_link_key_with_revision("abc123", 1_700_000_000, 2, FormatType::Pdf, 1.0, None);
        assert_eq!(
            etag_from_digest(&link_pdf_1x),
            etag_from_digest(&link_pdf_rev1)
        );
        assert_ne!(
            etag_from_digest(&link_pdf_rev1),
            etag_from_digest(&link_pdf_rev2)
        );
    }

    #[test]
    fn cached_http_payload_negotiates_etag_and_encodings() {
        let raw = "hello world repeated content ".repeat(40);
        let payload = CachedHttpPayload::new(
            Bytes::from(raw.clone()),
            HeaderValue::from_static("text/plain; charset=utf-8"),
            HeaderValue::from_static("public, max-age=300"),
            true,
        );
        assert!(!payload.br.is_empty());
        assert!(!payload.gzip.is_empty());
        assert!(payload.br.len() < payload.identity.len());
        assert!(payload.gzip.len() < payload.identity.len());

        let mut if_none_match = HeaderMap::new();
        if_none_match.insert(header::IF_NONE_MATCH, payload.etag.clone());
        let not_modified = payload.to_response(&if_none_match);
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);

        let mut br_headers = HeaderMap::new();
        br_headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br"),
        );
        let br_resp = payload.to_response(&br_headers);
        assert_eq!(br_resp.status(), StatusCode::OK);
        assert_eq!(
            br_resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "br"
        );

        let mut gz_headers = HeaderMap::new();
        gz_headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let gz_resp = payload.to_response(&gz_headers);
        assert_eq!(gz_resp.status(), StatusCode::OK);
        assert_eq!(
            gz_resp.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
    }
}
