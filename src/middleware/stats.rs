use axum::{body::Body, http::Request, middleware::Next, response::Response};
use std::time::Instant;
use tracing::{Level, info};
use urlencoding::decode;

use crate::util::get_header_str;

pub async fn access_log(req: Request<Body>, next: Next) -> Response {
    if !tracing::enabled!(Level::INFO) {
        return next.run(req).await;
    }

    let start_at = Instant::now();
    let method = req.method().clone();
    let raw_uri = req.uri().to_string();
    let uri = if raw_uri.contains('%')
        && let Ok(decoded) = decode(&raw_uri)
    {
        decoded.into_owned()
    } else {
        raw_uri
    };
    let x_forwarded_for = get_header_str(req.headers(), "X-Forwarded-For").to_string();
    let referrer = get_header_str(req.headers(), "Referer").to_string();

    let resp = next.run(req).await;

    let ip = x_forwarded_for
        .split(',')
        .next()
        .unwrap_or("unknown")
        .trim();
    let ip = if ip.is_empty() { "unknown" } else { ip };
    let status = resp.status().as_u16();
    let cost = start_at.elapsed().as_millis() as i64;

    info!(
        category = "access",
        ip,
        x_forwarded_for,
        referrer,
        method = method.as_str(),
        uri,
        status,
        cost,
    );

    resp
}
