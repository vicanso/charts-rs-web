use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use hex::encode;
use once_cell::sync::Lazy;
use parking_lot::RwLock;
use rust_embed::RustEmbed;
use std::collections::HashMap;
use std::sync::Arc;

use crate::cache::CachedHttpPayload;

#[derive(RustEmbed)]
#[folder = "dist/"]
struct Assets;

static ASSET_CACHE: Lazy<RwLock<HashMap<String, Arc<CachedHttpPayload>>>> =
    Lazy::new(|| RwLock::new(HashMap::new()));

fn is_compressible_mime(mime_type: &str) -> bool {
    mime_type.starts_with("text/")
        || mime_type.contains("javascript")
        || mime_type.contains("json")
        || mime_type.contains("svg")
        || mime_type.contains("xml")
}

fn build_static_payload(file_path: &str) -> Option<Arc<CachedHttpPayload>> {
    let file = Assets::get(file_path)?;
    let hash_hex = encode(file.metadata.sha256_hash());
    let short_hash = &hash_hex[..8];
    let mime_type = file.metadata.mimetype();
    let entity_tag = format!("\"{:x}-{short_hash}\"", file.data.len());
    let etag =
        HeaderValue::from_str(&entity_tag).unwrap_or_else(|_| HeaderValue::from_static("\"0\""));
    let content_type = HeaderValue::from_str(mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));

    let cache_control = if mime_type.contains("html") {
        HeaderValue::from_static("public, max-age=0")
    } else if file_path.starts_with("assets/") {
        HeaderValue::from_static("public, max-age=31536000, s-maxage=3600, immutable")
    } else {
        HeaderValue::from_static("public, max-age=31536000, s-maxage=3600")
    };

    let identity = Bytes::from(file.data.into_owned());
    let payload = CachedHttpPayload::with_etag(
        identity,
        etag,
        content_type,
        cache_control,
        is_compressible_mime(mime_type),
    );
    Some(Arc::new(payload))
}

fn get_cached_asset(file_path: &str) -> Option<Arc<CachedHttpPayload>> {
    if let Some(found) = ASSET_CACHE.read().get(file_path) {
        return Some(found.clone());
    }
    let built = build_static_payload(file_path)?;
    let mut guard = ASSET_CACHE.write();
    Some(
        guard
            .entry(file_path.to_string())
            .or_insert_with(|| built)
            .clone(),
    )
}

pub fn get_static_response(file_path: &str, req_headers: &HeaderMap) -> Response {
    match get_cached_asset(file_path) {
        Some(payload) => payload.to_response(req_headers),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
