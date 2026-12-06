use axum::http::{HeaderMap, HeaderValue, header};
use axum::{body::Body, http::Request, middleware::Next, response::Response};

mod stats;

pub use stats::access_log;

/// 如果未设置cache-control，则设置为no-cache
fn set_no_cache_if_not_exist(headers: &mut HeaderMap<HeaderValue>) {
    if !headers.contains_key(header::CACHE_CONTROL) {
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
}

pub async fn entry(req: Request<Body>, next: Next) -> Response {
    let mut resp = next.run(req).await;
    set_no_cache_if_not_exist(resp.headers_mut());
    resp
}
