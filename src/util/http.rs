use axum::http::{HeaderMap, HeaderValue};

/// 获取http头的值（借用切片，无分配）
pub fn get_header_str<'a>(headers: &'a HeaderMap<HeaderValue>, key: &str) -> &'a str {
    headers
        .get(key)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}
