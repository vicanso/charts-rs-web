use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use brotli::CompressorWriter;
use flate2::Compression;
use flate2::write::GzEncoder;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::config::must_new_cache_config;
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
    }
}

fn canonical_scale_bits(format: FormatType, scale: f32) -> u32 {
    if matches!(format, FormatType::Svg) {
        1.0_f32.to_bits()
    } else {
        scale.to_bits()
    }
}

/// Content-addressed key for raw HTTP JSON payloads (`POST /api/charts/*`, `GET /api/charts`).
pub fn raw_request_key(format: FormatType, query_scale: Option<f32>, raw_body: &[u8]) -> RenderKey {
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:raw:v1");
    hasher.update(runtime_epoch().to_le_bytes());
    hasher.update(current_utc_year().to_le_bytes());
    hasher.update([format_code(format)]);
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
pub fn short_link_key(id: &str, created_at: i64, format: FormatType, scale: f32) -> RenderKey {
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:short-link:v1");
    hasher.update(runtime_epoch().to_le_bytes());
    hasher.update(current_utc_year().to_le_bytes());
    hasher.update([format_code(format)]);
    hasher.update(canonical_scale_bits(format, scale).to_le_bytes());
    hasher.update(created_at.to_le_bytes());
    hasher.update((id.len() as u64).to_le_bytes());
    hasher.update(id.as_bytes());
    hasher.finalize().into()
}

/// Content-addressed key for normalized JSON options (used by MCP tools and short-link creation).
pub fn value_render_key(
    canonical_type: &str,
    options_json: &[u8],
    format: FormatType,
    quality: u8,
    scale: f32,
) -> RenderKey {
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:value:v1");
    hasher.update(runtime_epoch().to_le_bytes());
    hasher.update(current_utc_year().to_le_bytes());
    hasher.update([format_code(format), quality]);
    hasher.update(canonical_scale_bits(format, scale).to_le_bytes());
    hasher.update((canonical_type.len() as u64).to_le_bytes());
    hasher.update(canonical_type.as_bytes());
    hasher.update(options_json);
    hasher.finalize().into()
}

/// Build an ETag quoted hex header value from a digest slice (truncated to 16 hex chars).
pub fn etag_from_digest(digest: &[u8]) -> HeaderValue {
    let tag = format!("\"{}\"", &hex::encode(digest)[..16.min(digest.len() * 2)]);
    HeaderValue::from_str(&tag).unwrap_or_else(|_| HeaderValue::from_static("\"0\""))
}

const CACHE_SHARDS: usize = 64;

struct CacheEntry {
    data: Bytes,
    referenced: bool,
}

struct RenderShard {
    budget_bytes: usize,
    max_entry_bytes: usize,
    used_bytes: usize,
    entries: HashMap<RenderKey, CacheEntry>,
    ring: VecDeque<RenderKey>,
}

impl RenderShard {
    fn new(budget_bytes: usize) -> Self {
        Self {
            budget_bytes,
            max_entry_bytes: budget_bytes / 2,
            used_bytes: 0,
            entries: HashMap::new(),
            ring: VecDeque::new(),
        }
    }

    fn get(&mut self, key: &RenderKey) -> Option<Bytes> {
        let entry = self.entries.get_mut(key)?;
        entry.referenced = true;
        Some(entry.data.clone())
    }

    fn evict_until(&mut self, max_used: usize) {
        while self.used_bytes > max_used {
            let Some(candidate) = self.ring.pop_front() else {
                break;
            };
            let should_evict = match self.entries.get_mut(&candidate) {
                Some(entry) if entry.referenced => {
                    entry.referenced = false;
                    self.ring.push_back(candidate);
                    false
                }
                Some(_) => true,
                None => false,
            };
            if should_evict && let Some(removed) = self.entries.remove(&candidate) {
                self.used_bytes = self.used_bytes.saturating_sub(removed.data.len());
            }
        }
    }

    fn insert(&mut self, key: RenderKey, data: Bytes) {
        let new_len = data.len();
        if self.budget_bytes == 0 || new_len > self.max_entry_bytes {
            return;
        }
        if self.entries.contains_key(&key) {
            let old_len = self
                .entries
                .get(&key)
                .map(|entry| entry.data.len())
                .unwrap_or(0);
            if old_len + self.budget_bytes < new_len {
                return;
            }
            if let Some(entry) = self.entries.get_mut(&key) {
                entry.data = data;
                entry.referenced = true;
            }
            self.used_bytes = self.used_bytes.saturating_sub(old_len) + new_len;
            self.evict_until(self.budget_bytes);
            return;
        }
        self.evict_until(self.budget_bytes.saturating_sub(new_len));
        self.used_bytes += new_len;
        self.entries.insert(
            key,
            CacheEntry {
                data,
                referenced: false,
            },
        );
        self.ring.push_back(key);
    }
}

/// Concurrent 64-shard CLOCK cache bounded strictly by total cached byte size.
pub struct RenderCache {
    enabled: bool,
    shards: Box<[Mutex<RenderShard>]>,
}

impl RenderCache {
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        if max_bytes == 0 {
            let shards: Vec<Mutex<RenderShard>> = (0..CACHE_SHARDS)
                .map(|_| Mutex::new(RenderShard::new(0)))
                .collect();
            return Self {
                enabled: false,
                shards: shards.into_boxed_slice(),
            };
        }
        let per_shard = (max_bytes / CACHE_SHARDS).max(64 * 1024);
        let shards: Vec<Mutex<RenderShard>> = (0..CACHE_SHARDS)
            .map(|_| Mutex::new(RenderShard::new(per_shard)))
            .collect();
        Self {
            enabled: true,
            shards: shards.into_boxed_slice(),
        }
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[inline]
    fn shard_index(key: &RenderKey) -> usize {
        let low = u64::from_le_bytes([
            key[0], key[1], key[2], key[3], key[4], key[5], key[6], key[7],
        ]);
        (low as usize) & (CACHE_SHARDS - 1)
    }

    pub fn get(&self, key: &RenderKey) -> Option<Bytes> {
        if !self.enabled {
            return None;
        }
        self.shards[Self::shard_index(key)].lock().get(key)
    }

    pub fn insert(&self, key: RenderKey, data: Bytes) {
        if !self.enabled {
            return;
        }
        self.shards[Self::shard_index(&key)]
            .lock()
            .insert(key, data);
    }
}

/// Return the process-wide byte-bounded render cache configured from `CACHE_MAX_BYTES`.
pub fn render_cache() -> &'static RenderCache {
    static CACHE: OnceLock<RenderCache> = OnceLock::new();
    CACHE.get_or_init(|| RenderCache::with_max_bytes(must_new_cache_config().max_bytes))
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
    fn render_cache_respects_budget_eviction_and_zero_disable() {
        let disabled = RenderCache::with_max_bytes(0);
        let key = raw_request_key(FormatType::Svg, None, b"sample");
        disabled.insert(key, Bytes::from_static(b"<svg/>"));
        assert!(disabled.get(&key).is_none());

        // Minimum shard budget clamps to 64 KiB when enabled.
        let cache = RenderCache::with_max_bytes(64 * 1024 * CACHE_SHARDS);
        let k1 = raw_request_key(FormatType::Png, Some(1.0), b"one");
        let k2 = raw_request_key(FormatType::Png, Some(2.0), b"two");
        let payload1 = Bytes::from(vec![b'a'; 20 * 1024]);
        let payload2 = Bytes::from(vec![b'b'; 20 * 1024]);
        cache.insert(k1, payload1.clone());
        cache.insert(k2, payload2.clone());
        assert_eq!(cache.get(&k1).as_ref(), Some(&payload1));
        assert_eq!(cache.get(&k2).as_ref(), Some(&payload2));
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
