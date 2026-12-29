use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{
    Extensions, HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode, Uri, header,
};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use jiff::Timestamp;
use parking_lot::RwLock;
use serde::Deserialize;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};

use crate::cache::{self, CachedHttpPayload};
use crate::config::{
    ProKeyConfig, WatermarkConfig, must_new_pro_key_config, must_new_render_limits,
    must_new_watermark_config,
};
use crate::dist::get_static_response;
use crate::error::{HttpError, HttpResult};
use crate::examples;
use crate::llms;
use crate::maps;
use crate::normalize::{NormalizeEnv, collect_font_warnings_with_fonts, normalize_chart_value_env};
use crate::pro_key::{
    AuthTier, ProKeyAuthError, ProKeyService, RateLimitDecision, RateLimiter, WebhookAction,
    constant_time_eq, parse_sponsor_webhook, short_link_read_secret, sign_short_link_read_hmac,
    sign_url_hmac_with_wm, verify_short_link_read_hmac, verify_signed_url_hmac_with_wm,
    verify_webhook_signature,
};
use crate::report::{self, ReportRenderRequest};
use crate::short_link::{
    CreateShortLinkOptions, MAX_CUSTOM_ID_LEN, MIN_CUSTOM_ID_LEN, ShortLinkService,
    is_valid_custom_id,
};
use crate::template::{self, TemplateSpec};
use charts_rs::RenderLimits;

#[cfg(test)]
use image::{ImageFormat, load};
#[cfg(test)]
use std::io::Cursor;

type EpochPayloadCache = OnceLock<RwLock<Option<(u64, Arc<CachedHttpPayload>)>>>;
type ThumbsCache = OnceLock<RwLock<HashMap<String, (u64, i32, Arc<CachedHttpPayload>)>>>;

#[derive(Clone)]
struct ControllerState {
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    rate_limiter: Arc<RateLimiter>,
    normalize_env: NormalizeEnv,
    watermark: WatermarkConfig,
}

#[allow(dead_code)]
pub fn new_router_with_short_links(short_links: Arc<ShortLinkService>) -> Router {
    let pro_keys = Arc::new(ProKeyService::new_memory(must_new_pro_key_config()));
    new_router_with_services(short_links, pro_keys)
}

#[allow(dead_code)]
pub fn new_router_with_services(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
) -> Router {
    new_router_with_services_and_watermark(short_links, pro_keys, must_new_watermark_config())
}

pub fn new_router_with_services_and_watermark(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    watermark: WatermarkConfig,
) -> Router {
    build_router(ControllerState {
        short_links,
        pro_keys,
        rate_limiter: Arc::new(RateLimiter::default()),
        normalize_env: NormalizeEnv::Runtime,
        watermark,
    })
}

#[cfg(test)]
pub(crate) fn new_router_with_short_links_and_env(
    short_links: Arc<ShortLinkService>,
    normalize_env: NormalizeEnv,
) -> Router {
    let pro_keys = Arc::new(ProKeyService::new_memory(must_new_pro_key_config()));
    new_router_with_services_and_env(short_links, pro_keys, normalize_env)
}

#[cfg(test)]
pub(crate) fn new_router_with_services_and_env(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    normalize_env: NormalizeEnv,
) -> Router {
    new_router_with_all(
        short_links,
        pro_keys,
        normalize_env,
        must_new_watermark_config(),
    )
}

#[cfg(test)]
pub(crate) fn new_router_with_all(
    short_links: Arc<ShortLinkService>,
    pro_keys: Arc<ProKeyService>,
    normalize_env: NormalizeEnv,
    watermark: WatermarkConfig,
) -> Router {
    build_router(ControllerState {
        short_links,
        pro_keys,
        rate_limiter: Arc::new(RateLimiter::default()),
        normalize_env,
        watermark,
    })
}

fn build_router(state: ControllerState) -> Router {
    let protected_routes = Router::new()
        .route("/api/charts", get(preview))
        .route("/api/charts/validate", post(validate_chart_http))
        .route("/api/charts/short-links", post(create_short_link))
        .route("/api/charts/signed-url", post(create_signed_url))
        .route(
            "/api/charts/short-links/{id}",
            get(get_short_link_meta).put(upsert_short_link),
        )
        .route("/s/{id}", get(preview_short_link))
        .route("/api/sources/convert", post(convert_source_http))
        .route("/api/templates/render", post(render_template_http))
        .route("/api/reports/render", post(render_report_http))
        .route("/api/charts/svg", post(chart_svg))
        .route("/api/charts/pdf", post(chart_pdf))
        .route("/api/charts/png", post(chart_png))
        .route("/api/charts/webp", post(chart_webp))
        .route("/api/charts/avif", post(chart_avif))
        .route("/api/charts/jpeg", post(chart_jpeg))
        .route_layer(from_fn_with_state(state.clone(), pro_auth_and_rate_limit));

    Router::new()
        .route("/ping", get(ping))
        .route("/openapi.json", get(get_openapi_json))
        .route("/llms.txt", get(get_llms_txt))
        .route("/llms-full.txt", get(get_llms_full_txt))
        .route("/api/basic-info", get(get_basic_info))
        .route("/api/examples", get(get_examples))
        .route("/api/examples/thumbs", get(get_example_thumbs))
        .route("/api/sources/formats", get(get_source_formats))
        .route("/api/fonts/default", get(get_default_font))
        .route("/api/presets", get(get_presets))
        .route("/api/presets/{name}", get(get_preset_detail))
        .route("/api/admin/pro-keys", post(admin_pro_keys))
        .route("/api/webhooks/sponsor", post(sponsor_webhook))
        .merge(protected_routes)
        .fallback(get(serve))
        .with_state(state)
}

pub(crate) fn extract_pro_key_from_request(headers: &HeaderMap, uri: &Uri) -> Option<String> {
    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = auth_val.trim();
        if trimmed.len() >= 6 && trimmed[..6].eq_ignore_ascii_case("bearer") {
            let after = &trimmed[6..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return Some(after.trim().to_string());
            }
        }
    }
    if let Some(header_val) = headers.get("x-pro-key").and_then(|v| v.to_str().ok()) {
        return Some(header_val.trim().to_string());
    }
    if let Some(query) = uri.query() {
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            if k == "key" {
                let decoded = urlencoding::decode(v)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| v.to_string());
                return Some(decoded.trim().to_string());
            }
        }
    }
    None
}

pub(crate) fn extract_client_ip(headers: &HeaderMap, extensions: &Extensions) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(ip) = xff
            .split(',')
            .rev()
            .map(str::trim)
            .find_map(|s| s.parse::<IpAddr>().ok())
    {
        return ip.to_string();
    }
    if let Some(real_ip) = headers.get("x-real-ip").and_then(|v| v.to_str().ok())
        && let Ok(ip) = real_ip.trim().parse::<IpAddr>()
    {
        return ip.to_string();
    }
    if let Some(connect_info) = extensions.get::<ConnectInfo<SocketAddr>>() {
        return connect_info.0.ip().to_string();
    }
    "unknown".to_string()
}

pub(crate) fn render_limits_for_tier(tier: &AuthTier, pro_cfg: &ProKeyConfig) -> RenderLimits {
    let mut limits = must_new_render_limits();
    if tier.is_pro() {
        limits.max_json_bytes = limits.max_json_bytes.max(pro_cfg.pro_max_json_bytes);
    }
    limits
}

#[derive(Clone)]
struct SignedUrlMeta {
    exp: i64,
    watermark_text: Option<String>,
}

#[derive(Deserialize, Default)]
struct SignedUrlQueryProbe {
    opts: Option<String>,
    format: Option<String>,
    scale: Option<String>,
    repair: Option<String>,
    wm: Option<String>,
    watermark_text: Option<String>,
    pk: Option<String>,
    exp: Option<String>,
    sig: Option<String>,
}

fn signed_url_error(message: &str, code: &str, status: u16) -> HttpError {
    HttpError {
        message: message.to_string(),
        category: "auth".to_string(),
        code: code.to_string(),
        status,
        extra: None,
    }
}

pub const MAX_BRAND_TEXT_CHARS: usize = 64;

pub(crate) fn effective_watermark_text(
    watermark: &WatermarkConfig,
    tier: &AuthTier,
) -> Option<String> {
    if tier.is_pro() || !watermark.enabled {
        return None;
    }
    let trimmed = watermark.text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Validate custom white-label brand text (`watermark_text` or `footer_text`).
/// Requires a Pro Key whenever `watermark.enabled` is true (including empty string attempts).
pub(crate) fn validate_custom_brand_text(
    watermark: &WatermarkConfig,
    tier: &AuthTier,
    raw: Option<&str>,
    field_name: &str,
) -> HttpResult<Option<String>> {
    let Some(raw_str) = raw else {
        return Ok(None);
    };
    if watermark.enabled && !tier.is_pro() {
        return Err(HttpError {
            message: format!("valid Pro Key required to customize `{field_name}`"),
            category: "auth".to_string(),
            code: "pro_key_required".to_string(),
            status: 401,
            extra: None,
        });
    }
    let trimmed = raw_str.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(HttpError {
            message: format!("`{field_name}` must be single-line without control characters"),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        });
    }
    if trimmed.chars().count() > MAX_BRAND_TEXT_CHARS {
        return Err(HttpError {
            message: format!("`{field_name}` must not exceed {MAX_BRAND_TEXT_CHARS} characters"),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        });
    }
    Ok(Some(trimmed.to_string()))
}

pub(crate) fn resolve_effective_watermark_text(
    watermark: &WatermarkConfig,
    tier: &AuthTier,
    custom_raw: Option<&str>,
) -> HttpResult<Option<String>> {
    if custom_raw.is_some() {
        validate_custom_brand_text(watermark, tier, custom_raw, "watermark_text")
    } else {
        Ok(effective_watermark_text(watermark, tier))
    }
}

pub(crate) fn extract_and_strip_watermark_text(
    value: &mut serde_json::Value,
) -> HttpResult<Option<String>> {
    let Some(obj) = value.as_object_mut() else {
        return Ok(None);
    };
    let Some(raw) = obj.remove("watermark_text") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(text) = raw.as_str() else {
        return Err(HttpError {
            message: "`watermark_text` must be a string".to_string(),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        });
    };
    Ok(Some(text.to_string()))
}

fn peek_body_watermark_text(raw: &[u8]) -> HttpResult<Option<String>> {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return Ok(None);
    };
    let Some(item) = val.as_object().and_then(|obj| obj.get("watermark_text")) else {
        return Ok(None);
    };
    if item.is_null() {
        return Ok(None);
    }
    let Some(text) = item.as_str() else {
        return Err(HttpError {
            message: "`watermark_text` must be a string".to_string(),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        });
    };
    Ok(Some(text.to_string()))
}

pub(crate) fn validate_fixed_short_link_id(tier: &AuthTier, raw_id: &str) -> HttpResult<String> {
    if !tier.is_pro() {
        return Err(HttpError {
            message: "valid Pro Key required to create or update fixed short links".to_string(),
            category: "auth".to_string(),
            code: "pro_key_required".to_string(),
            status: 401,
            extra: None,
        });
    }
    let id = raw_id.trim();
    if !is_valid_custom_id(id) {
        return Err(HttpError {
            message: format!(
                "short_link_id must be {MIN_CUSTOM_ID_LEN}..={MAX_CUSTOM_ID_LEN} characters of ASCII letters, digits, '_', or '-'"
            ),
            category: "short_link".to_string(),
            code: "invalid_short_link_id".to_string(),
            status: 400,
            extra: None,
        });
    }
    Ok(id.to_string())
}

async fn authenticate_signed_url_request(
    state: &ControllerState,
    method: &Method,
    uri: &Uri,
) -> Result<Option<(AuthTier, SignedUrlMeta)>, HttpError> {
    if method != Method::GET || uri.path() != "/api/charts" {
        return Ok(None);
    }

    let probe = match Query::<SignedUrlQueryProbe>::try_from_uri(uri) {
        Ok(Query(probe)) => probe,
        Err(_) => {
            let has_sig_param = uri.query().is_some_and(|q| {
                q.split('&').any(|pair| {
                    let key = pair.split_once('=').map(|(k, _)| k).unwrap_or(pair);
                    matches!(key, "pk" | "exp" | "sig")
                })
            });
            if has_sig_param {
                return Err(signed_url_error(
                    "malformed signed URL query parameters",
                    "invalid_signature",
                    401,
                ));
            }
            return Ok(None);
        }
    };

    if probe.pk.is_none() && probe.exp.is_none() && probe.sig.is_none() {
        return Ok(None);
    }

    if let (Some(wm), Some(wt)) = (probe.wm.as_deref(), probe.watermark_text.as_deref())
        && wm != wt
    {
        return Err(signed_url_error(
            "conflicting watermark parameters in signed URL",
            "invalid_signature",
            401,
        ));
    }
    let signed_wm = probe.wm.as_deref().or(probe.watermark_text.as_deref());
    if signed_wm.is_some_and(|s| s.is_empty() || s != s.trim()) {
        return Err(signed_url_error(
            "invalid watermark parameter in signed URL",
            "invalid_signature",
            401,
        ));
    }

    let pk = probe
        .pk
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| signed_url_error("missing `pk` in signed URL", "invalid_signature", 401))?;
    let raw_exp = probe
        .exp
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| signed_url_error("missing `exp` in signed URL", "invalid_signature", 401))?;
    let exp: i64 = raw_exp.parse().map_err(|_| {
        signed_url_error(
            "invalid `exp` timestamp in signed URL",
            "invalid_signature",
            401,
        )
    })?;
    let sig = probe
        .sig
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| signed_url_error("missing `sig` in signed URL", "invalid_signature", 401))?;
    let opts = probe.opts.as_deref().ok_or_else(|| {
        signed_url_error("missing `opts` in signed URL", "invalid_signature", 401)
    })?;

    let format = match probe.format.as_deref() {
        Some(raw) => FormatType::from_str_strict(raw).map_err(|_| {
            signed_url_error("invalid `format` in signed URL", "invalid_signature", 401)
        })?,
        None => FormatType::Svg,
    };
    let scale = match probe.scale.as_deref() {
        Some(raw) => raw.trim().parse::<f32>().map_err(|_| {
            signed_url_error("invalid `scale` in signed URL", "invalid_signature", 401)
        })?,
        None => DEFAULT_HTTP_SCALE,
    };
    let repair = match probe.repair.as_deref() {
        Some(raw) => raw.trim().parse::<bool>().map_err(|_| {
            signed_url_error("invalid `repair` in signed URL", "invalid_signature", 401)
        })?,
        None => state.normalize_env.config().default_repair,
    };

    let (signing_secret, key_expires_at) = match state.pro_keys.active_signing_secret(pk).await {
        Ok(res) => res,
        Err(ProKeyAuthError::Expired) => {
            return Err(signed_url_error(
                "signing Pro Key has expired",
                "expired_signature",
                401,
            ));
        }
        Err(ProKeyAuthError::Invalid(_)) => {
            return Err(signed_url_error(
                "invalid or revoked signing Pro Key",
                "invalid_signature",
                401,
            ));
        }
        Err(err @ ProKeyAuthError::Backend(_)) => return Err(HttpError::from(err)),
    };

    if !verify_signed_url_hmac_with_wm(
        &signing_secret,
        sig,
        opts,
        format.as_str(),
        scale,
        repair,
        exp,
        signed_wm,
    ) {
        return Err(signed_url_error(
            "invalid signed URL signature",
            "invalid_signature",
            401,
        ));
    }

    let now = Timestamp::now().as_second();
    if now >= exp || key_expires_at.is_some_and(|key_exp| now >= key_exp) {
        return Err(signed_url_error(
            "signed URL has expired",
            "expired_signature",
            401,
        ));
    }

    Ok(Some((
        AuthTier::Pro {
            key_id: pk.to_string(),
        },
        SignedUrlMeta {
            exp,
            watermark_text: signed_wm.map(ToString::to_string),
        },
    )))
}

pub(crate) fn rate_limited_response(retry_after_secs: u64) -> Response {
    let mut resp = HttpError {
        message: "rate limit exceeded; retry later".to_string(),
        category: "rate_limit".to_string(),
        code: "rate_limited".to_string(),
        status: 429,
        extra: None,
    }
    .into_response();
    if let Ok(val) = HeaderValue::from_str(&retry_after_secs.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, val);
    }
    resp
}

async fn pro_auth_and_rate_limit(
    State(state): State<ControllerState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let (tier, signed_exp) =
        match authenticate_signed_url_request(&state, req.method(), req.uri()).await {
            Ok(Some((tier, exp))) => (tier, Some(exp)),
            Ok(None) => match extract_pro_key_from_request(req.headers(), req.uri()) {
                None => (AuthTier::Free, None),
                Some(raw_key) => match state.pro_keys.authenticate(&raw_key).await {
                    Ok(tier) => (tier, None),
                    Err(err) => return HttpError::from(err).into_response(),
                },
            },
            Err(err) => return err.into_response(),
        };

    let (bucket_key, rpm) = match &tier {
        AuthTier::Pro { key_id } => (format!("key:{key_id}"), state.pro_keys.config().pro_rpm),
        AuthTier::Free => {
            let ip = extract_client_ip(req.headers(), req.extensions());
            (format!("ip:{ip}"), state.pro_keys.config().free_rpm)
        }
    };

    if let RateLimitDecision::Limited { retry_after_secs } =
        state.rate_limiter.check_and_take(&bucket_key, rpm)
    {
        return rate_limited_response(retry_after_secs);
    }

    req.extensions_mut().insert(tier);
    if let Some(meta) = signed_exp {
        req.extensions_mut().insert(meta);
    }
    next.run(req).await
}

#[derive(Deserialize)]
struct PrevieParams {
    opts: String,
    format: Option<String>,
    scale: Option<f32>,
    repair: Option<bool>,
    wm: Option<String>,
    watermark_text: Option<String>,
}

#[derive(Deserialize, Default)]
struct RenderQuery {
    scale: Option<f32>,
    repair: Option<bool>,
    watermark_text: Option<String>,
}

#[derive(Deserialize, Default)]
struct ThumbsQuery {
    theme: Option<String>,
}

fn append_normalization_headers(
    headers: &mut HeaderMap,
    applied_fixes: usize,
    auto_font: Option<&str>,
) {
    if applied_fixes > 0
        && let Ok(val) = HeaderValue::from_str(&applied_fixes.to_string())
    {
        headers.insert(HeaderName::from_static("x-charts-applied-fixes"), val);
    }
    if let Some(font) = auto_font.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(val) = HeaderValue::from_str(font)
    {
        headers.insert(HeaderName::from_static("x-charts-auto-font"), val);
    }
}

async fn preview(
    State(state): State<ControllerState>,
    tier: Option<Extension<AuthTier>>,
    signed_meta: Option<Extension<SignedUrlMeta>>,
    headers: HeaderMap,
    Query(params): Query<PrevieParams>,
) -> HttpResult<Response> {
    let format = match params
        .format
        .as_deref()
        .unwrap_or_default()
        .to_lowercase()
        .as_str()
    {
        "pdf" => FormatType::Pdf,
        "png" => FormatType::Png,
        "webp" => FormatType::Webp,
        "avif" => FormatType::Avif,
        "jpeg" | "jpg" => FormatType::Jpeg,
        _ => FormatType::Svg,
    };
    maps::init_builtin_maps();
    let raw_bytes = Bytes::from(params.opts.into_bytes());
    let tier = tier.map(|Extension(t)| t).unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    validate_render_input_with_limits(&raw_bytes, params.scale, &limits)?;
    let cfg = state.normalize_env.config();
    let repair = params.repair.unwrap_or(cfg.default_repair);
    let watermark_text = match &signed_meta {
        Some(Extension(meta)) => meta.watermark_text.clone(),
        None => {
            let body_wm = peek_body_watermark_text(&raw_bytes)?;
            let raw_wm = params
                .watermark_text
                .as_deref()
                .or(params.wm.as_deref())
                .or(body_wm.as_deref());
            resolve_effective_watermark_text(&state.watermark, &tier, raw_wm)?
        }
    };
    let etag = state.normalize_env.scope(|| {
        cache::etag_from_digest(&cache::raw_request_key(
            format,
            params.scale,
            repair,
            &cfg.default_cjk_font,
            watermark_text.as_deref(),
            &raw_bytes,
        ))
    });
    let cache_control = match signed_meta {
        Some(Extension(SignedUrlMeta { exp, .. })) => {
            let remaining = (exp - Timestamp::now().as_second()).clamp(1, 86_400);
            HeaderValue::from_str(&format!(
                "public, max-age={remaining}, s-maxage={remaining}"
            ))
            .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60"))
        }
        None => HeaderValue::from_static("public, max-age=3600, s-maxage=86400"),
    };
    if cache::matches_if_none_match(&headers, &etag) {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, etag), (header::CACHE_CONTROL, cache_control)],
        )
            .into_response());
    }
    let rendered = render_bytes_with_env(
        raw_bytes,
        format,
        params.scale,
        limits,
        Some(repair),
        watermark_text,
        state.normalize_env,
    )
    .await?;
    let mut resp = (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(format.mime()),
            ),
            (header::CACHE_CONTROL, cache_control),
            (header::ETAG, etag),
        ],
        rendered.bytes,
    )
        .into_response();
    append_normalization_headers(
        resp.headers_mut(),
        rendered.applied_fixes,
        rendered.auto_font.as_deref(),
    );
    Ok(resp)
}

/// 读取指定字节上限的http body
async fn read_http_body_with_limit(
    request: Request<Body>,
    max_bytes: usize,
    category: &str,
    label: &str,
) -> HttpResult<Bytes> {
    let (_, mut body) = request.into_parts();
    let mut buf = Vec::new();
    while let Some(frame_res) = body.frame().await {
        let frame = frame_res
            .map_err(|err| HttpError::new_with_category(&err.to_string(), "body_to_bytes"))?;
        if let Ok(chunk) = frame.into_data() {
            let new_len = buf.len().saturating_add(chunk.len());
            if new_len > max_bytes {
                return Err(HttpError {
                    message: format!(
                        "{label} ({new_len} bytes) exceeds max_json_bytes ({max_bytes})"
                    ),
                    category: category.to_string(),
                    code: "limit_exceeded".to_string(),
                    ..Default::default()
                });
            }
            buf.extend_from_slice(&chunk);
        }
    }
    Ok(Bytes::from(buf))
}

async fn ping() -> HttpResult<&'static str> {
    Ok("pong")
}

async fn serve(headers: HeaderMap, uri: Uri) -> Response {
    let mut filename = &uri.path()[1..];
    // html无版本号，因此不设置缓存
    if filename.is_empty() {
        filename = "index.html";
    }
    get_static_response(filename, &headers)
}

#[derive(Debug, Clone, Serialize)]
struct BasicInfoResult {
    pub families: Vec<String>,
    pub themes: Vec<String>,
    pub maps: Vec<String>,
    pub chart_types: Vec<&'static str>,
    pub version: String,
    pub diagram_languages: Vec<charts_rs::DiagramLanguageInfo>,
    pub source_formats: Vec<charts_rs::SourceFormatInfo>,
}

fn build_basic_info_payload() -> HttpResult<Arc<CachedHttpPayload>> {
    maps::init_builtin_maps();
    // charts-rs按名称排序返回，将默认字体调整至最前
    let mut families = charts_rs::get_font_families()?;
    if let Some(index) = families
        .iter()
        .position(|item| item == charts_rs::DEFAULT_FONT_FAMILY)
    {
        let family = families.remove(index);
        families.insert(0, family);
    }
    let themes = charts_rs::list_registered_themes();
    let maps = charts_rs::list_geo_json();
    let chart_types = charts_rs::list_chart_types().to_vec();
    let diagram_languages = charts_rs::list_diagram_languages();
    let source_formats = charts_rs::list_source_formats();
    let json = serde_json::to_vec(&BasicInfoResult {
        families,
        themes,
        maps,
        chart_types,
        version: charts_rs::version().to_string(),
        diagram_languages,
        source_formats,
    })?;
    Ok(Arc::new(CachedHttpPayload::new(
        Bytes::from(json),
        HeaderValue::from_static("application/json"),
        HeaderValue::from_static("no-cache"),
        true,
    )))
}

async fn get_basic_info(
    State(state): State<ControllerState>,
    headers: HeaderMap,
) -> HttpResult<Response> {
    if state.normalize_env.is_scoped() {
        let payload = state.normalize_env.scope(build_basic_info_payload)?;
        return Ok(payload.to_response(&headers));
    }
    static CACHE: EpochPayloadCache = OnceLock::new();
    let epoch = cache::runtime_epoch();
    let lock = CACHE.get_or_init(|| RwLock::new(None));
    if let Some((cached_epoch, payload)) = lock.read().as_ref()
        && *cached_epoch == epoch
    {
        return Ok(payload.to_response(&headers));
    }
    let payload = build_basic_info_payload()?;
    *lock.write() = Some((epoch, payload.clone()));
    Ok(payload.to_response(&headers))
}

async fn get_examples(headers: HeaderMap) -> HttpResult<Response> {
    static CACHE: OnceLock<Arc<CachedHttpPayload>> = OnceLock::new();
    let payload = CACHE.get_or_init(|| {
        maps::init_builtin_maps();
        let json = serde_json::to_vec(examples::catalog()).unwrap_or_default();
        Arc::new(CachedHttpPayload::new(
            Bytes::from(json),
            HeaderValue::from_static("application/json"),
            HeaderValue::from_static("public, max-age=300"),
            true,
        ))
    });
    Ok(payload.to_response(&headers))
}

async fn get_source_formats(headers: HeaderMap) -> HttpResult<Response> {
    static CACHE: OnceLock<Arc<CachedHttpPayload>> = OnceLock::new();
    let payload = CACHE.get_or_init(|| {
        let json = serde_json::to_vec(&charts_rs::list_source_formats()).unwrap_or_default();
        Arc::new(CachedHttpPayload::new(
            Bytes::from(json),
            HeaderValue::from_static("application/json"),
            HeaderValue::from_static("public, max-age=300"),
            true,
        ))
    });
    Ok(payload.to_response(&headers))
}

fn build_example_thumbs_payload(theme_name: &str) -> HttpResult<Arc<CachedHttpPayload>> {
    maps::init_builtin_maps();
    let limits = must_new_render_limits();
    let limits_ref = &limits;
    let items: Vec<&examples::ExampleItem> = examples::all_examples().collect();
    let workers = num_cpus::get().clamp(1, 8).min(items.len().max(1));
    let chunk_size = items.len().div_ceil(workers);

    let chunk_results: Vec<HttpResult<Vec<(&'static str, String)>>> = std::thread::scope(|s| {
        let handles: Vec<_> = items
            .chunks(chunk_size)
            .map(|chunk| {
                s.spawn(move || {
                    let mut rendered = Vec::with_capacity(chunk.len());
                    for item in chunk {
                        let mut opts = item.options.clone();
                        if let Some(obj) = opts.as_object_mut() {
                            obj.insert(
                                "type".to_string(),
                                serde_json::Value::String(item.chart_type.clone()),
                            );
                            obj.insert(
                                "theme".to_string(),
                                serde_json::Value::String(theme_name.to_string()),
                            );
                            obj.insert("compact".to_string(), serde_json::Value::Bool(true));
                        }
                        let (target_type, target_opts) =
                            resolve_render_target(&item.chart_type, &opts, limits_ref)?;
                        let svg = charts_rs::render_chart_from_value_with_limits(
                            target_type,
                            &target_opts,
                            limits_ref,
                        )?;
                        rendered.push((item.id.as_str(), svg));
                    }
                    Ok(rendered)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join().map_err(|_| {
                    HttpError::new_with_category("thumbnail worker panicked", "render_task")
                })?
            })
            .collect()
    });

    let mut map: BTreeMap<&'static str, String> = BTreeMap::new();
    for res in chunk_results {
        for (id, svg) in res? {
            map.insert(id, svg);
        }
    }
    let json = serde_json::to_vec(&map)?;
    Ok(Arc::new(CachedHttpPayload::new(
        Bytes::from(json),
        HeaderValue::from_static("application/json"),
        HeaderValue::from_static("public, max-age=300"),
        true,
    )))
}

async fn get_example_thumbs(
    headers: HeaderMap,
    Query(query): Query<ThumbsQuery>,
) -> HttpResult<Response> {
    static THUMBS_CACHE: ThumbsCache = OnceLock::new();

    let requested = query.theme.as_deref().map(str::trim).unwrap_or("");
    let theme_name = if requested.is_empty() {
        "ant"
    } else {
        requested
    };
    if !charts_rs::list_registered_themes()
        .iter()
        .any(|t| t == theme_name)
    {
        return Err(HttpError {
            message: format!("unsupported theme `{theme_name}`"),
            category: "charts".to_string(),
            code: "invalid_theme".to_string(),
            ..Default::default()
        });
    }

    let epoch = cache::runtime_epoch();
    let year = cache::current_utc_year();
    let cache_lock = THUMBS_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some((cached_epoch, cached_year, payload)) = cache_lock.read().get(theme_name)
        && *cached_epoch == epoch
        && *cached_year == year
    {
        return Ok(payload.to_response(&headers));
    }

    let theme_owned = theme_name.to_string();
    let payload = tokio::task::spawn_blocking(move || build_example_thumbs_payload(&theme_owned))
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;
    cache_lock
        .write()
        .insert(theme_name.to_string(), (epoch, year, payload.clone()));
    Ok(payload.to_response(&headers))
}

async fn get_llms_txt(headers: HeaderMap) -> HttpResult<Response> {
    static CACHE: EpochPayloadCache = OnceLock::new();
    let epoch = cache::runtime_epoch();
    let lock = CACHE.get_or_init(|| RwLock::new(None));
    if let Some((cached_epoch, payload)) = lock.read().as_ref()
        && *cached_epoch == epoch
    {
        return Ok(payload.to_response(&headers));
    }
    let body = tokio::task::spawn_blocking(llms::render_llms_txt)
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "llms_task"))?;
    let payload = Arc::new(CachedHttpPayload::new(
        Bytes::from(body),
        HeaderValue::from_static("text/markdown; charset=utf-8"),
        HeaderValue::from_static("public, max-age=300"),
        true,
    ));
    *lock.write() = Some((epoch, payload.clone()));
    Ok(payload.to_response(&headers))
}

async fn get_llms_full_txt(headers: HeaderMap) -> HttpResult<Response> {
    static CACHE: EpochPayloadCache = OnceLock::new();
    let epoch = cache::runtime_epoch();
    let lock = CACHE.get_or_init(|| RwLock::new(None));
    if let Some((cached_epoch, payload)) = lock.read().as_ref()
        && *cached_epoch == epoch
    {
        return Ok(payload.to_response(&headers));
    }
    let body = tokio::task::spawn_blocking(llms::render_llms_full_txt)
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "llms_task"))?;
    let payload = Arc::new(CachedHttpPayload::new(
        Bytes::from(body),
        HeaderValue::from_static("text/markdown; charset=utf-8"),
        HeaderValue::from_static("public, max-age=300"),
        true,
    ));
    *lock.write() = Some((epoch, payload.clone()));
    Ok(payload.to_response(&headers))
}

async fn get_openapi_json(State(state): State<ControllerState>, headers: HeaderMap) -> Response {
    let server_url = if !state.short_links.base_url().is_empty() {
        state.short_links.base_url().to_string()
    } else {
        resolve_request_origin(&headers).unwrap_or_default()
    };
    let spec = crate::openapi::build_openapi_spec(&server_url);
    let mut resp = Json(spec).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=60"),
    );
    resp.headers_mut().insert(
        header::VARY,
        HeaderValue::from_static("host, x-forwarded-proto"),
    );
    resp
}

/// 返回图表默认使用的字体(Roboto)，
/// 浏览器若未安装该字体，svg中的文本会以其它字体展示，与服务端计算文本宽度所使用的字体不一致，
/// 因此提供给页面加载
async fn get_default_font(headers: HeaderMap) -> Response {
    static FONT_PAYLOAD: OnceLock<CachedHttpPayload> = OnceLock::new();
    let payload = FONT_PAYLOAD.get_or_init(|| {
        CachedHttpPayload::new(
            Bytes::from_static(charts_rs::DEFAULT_FONT_DATA),
            HeaderValue::from_static("font/ttf"),
            HeaderValue::from_static("public, max-age=604800"),
            false,
        )
    });
    payload.to_response(&headers)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatType {
    Svg,
    Pdf,
    Png,
    Webp,
    Avif,
    Jpeg,
}

impl FormatType {
    /// 输出格式对应的mime类型
    pub fn mime(&self) -> &'static str {
        match self {
            FormatType::Svg => mime::IMAGE_SVG.as_ref(),
            FormatType::Pdf => mime::APPLICATION_PDF.as_ref(),
            FormatType::Png => mime::IMAGE_PNG.as_ref(),
            FormatType::Webp => "image/webp",
            FormatType::Avif => "image/avif",
            FormatType::Jpeg => mime::IMAGE_JPEG.as_ref(),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            FormatType::Svg => "svg",
            FormatType::Pdf => "pdf",
            FormatType::Png => "png",
            FormatType::Webp => "webp",
            FormatType::Avif => "avif",
            FormatType::Jpeg => "jpeg",
        }
    }

    pub fn from_str_strict(raw: &str) -> HttpResult<Self> {
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "" | "svg" => Ok(FormatType::Svg),
            "pdf" => Ok(FormatType::Pdf),
            "png" => Ok(FormatType::Png),
            "webp" => Ok(FormatType::Webp),
            "avif" => Ok(FormatType::Avif),
            "jpeg" | "jpg" => Ok(FormatType::Jpeg),
            other => Err(HttpError {
                message: format!(
                    "unsupported format `{other}`; expected svg, pdf, png, jpeg, webp, or avif"
                ),
                category: "charts".to_string(),
                code: "invalid_format".to_string(),
                ..Default::default()
            }),
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "svg" => Some(FormatType::Svg),
            "pdf" => Some(FormatType::Pdf),
            "png" => Some(FormatType::Png),
            "webp" => Some(FormatType::Webp),
            "avif" => Some(FormatType::Avif),
            "jpeg" | "jpg" => Some(FormatType::Jpeg),
            _ => None,
        }
    }
}

pub const MIN_SCALE: f32 = 1.0;
pub const MAX_SCALE: f32 = 4.0;
pub const DEFAULT_HTTP_SCALE: f32 = 1.0;
pub const DEFAULT_MCP_SCALE: f32 = 2.0;

pub fn validate_scale(scale: f32) -> HttpResult<f32> {
    if !scale.is_finite() || !(MIN_SCALE..=MAX_SCALE).contains(&scale) {
        return Err(HttpError {
            message: format!("scale must be between {MIN_SCALE} and {MAX_SCALE} (got {scale})"),
            category: "charts".to_string(),
            code: "invalid_scale".to_string(),
            ..Default::default()
        });
    }
    Ok(scale)
}

pub fn extract_and_strip_scale(value: &mut serde_json::Value) -> HttpResult<Option<f32>> {
    let Some(obj) = value.as_object_mut() else {
        return Ok(None);
    };
    let Some(raw) = obj.remove("scale") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let Some(num) = raw.as_f64() else {
        return Err(HttpError {
            message: "scale must be a number between 1 and 4".to_string(),
            category: "charts".to_string(),
            code: "invalid_scale".to_string(),
            ..Default::default()
        });
    };
    validate_scale(num as f32).map(Some)
}

fn parse_svg_attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let bytes = tag.as_bytes();
    let mut offset = 0;
    while let Some(pos) = tag[offset..].find(name) {
        let start = offset + pos;
        let after = start + name.len();
        let preceded_by_ws = start > 0 && bytes[start - 1].is_ascii_whitespace();
        if preceded_by_ws {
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

pub fn parse_svg_dimensions(svg: &str) -> Option<(f32, f32)> {
    let start = svg.find("<svg")?;
    let tag_end = svg[start..].find('>')? + start;
    let tag = &svg[start..=tag_end];
    if let (Some(w_raw), Some(h_raw)) =
        (parse_svg_attr(tag, "width"), parse_svg_attr(tag, "height"))
        && let (Some(w), Some(h)) = (parse_svg_length(w_raw), parse_svg_length(h_raw))
    {
        return Some((w, h));
    }
    if let Some(vb) = parse_svg_attr(tag, "viewBox") {
        let nums: Vec<f32> = vb
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() >= 4
            && nums[2].is_finite()
            && nums[2] > 0.0
            && nums[3].is_finite()
            && nums[3] > 0.0
        {
            return Some((nums[2], nums[3]));
        }
    }
    None
}

async fn render_from_bdoy(
    state: ControllerState,
    format: FormatType,
    query: RenderQuery,
    req: Request<Body>,
) -> HttpResult<Response> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "charts", "JSON payload").await?;
    let body_wm = peek_body_watermark_text(&buf)?;
    let raw_wm = query.watermark_text.as_deref().or(body_wm.as_deref());
    let watermark_text = resolve_effective_watermark_text(&state.watermark, &tier, raw_wm)?;
    render_with_env(
        buf,
        format,
        query.scale,
        limits,
        query.repair,
        watermark_text,
        state.normalize_env,
    )
    .await
}

/// 将历史/缺省的图表、图语言与工程源格式类型别名规范化为 charts-rs 的规范类型名
pub fn normalize_chart_type(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed {
        "" => "bar",
        "multi_chart" => "multi",
        // guage为历史拼写，保留兼容
        "guage" => "gauge",
        "graphviz" => "dot",
        "puml" | "plant_uml" => "plantuml",
        "structurizr" => "c4",
        "bob" => "svgbob",
        "wave_drom" => "wavedrom",
        other => charts_rs::SourceFormat::parse(other)
            .map(|fmt| fmt.as_str())
            .unwrap_or(other),
    }
}

pub(crate) fn is_source_chart_type(chart_type: &str) -> bool {
    chart_type == "source" || charts_rs::SourceFormat::parse(chart_type).is_some()
}

pub(crate) fn resolve_render_target<'a>(
    chart_type: &'a str,
    value: &'a serde_json::Value,
    limits: &RenderLimits,
) -> HttpResult<(&'a str, Cow<'a, serde_json::Value>)> {
    let canonical = normalize_chart_type(chart_type);
    if !is_source_chart_type(canonical) {
        return Ok((canonical, Cow::Borrowed(value)));
    }

    let source_fmt = if canonical == "source" {
        let raw_fmt = value
            .get("format")
            .or_else(|| value.get("source_format"))
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        charts_rs::SourceFormat::parse(raw_fmt).ok_or_else(|| HttpError {
            message: if raw_fmt.trim().is_empty() {
                "type `source` requires a `format` (or `source_format`) field".to_string()
            } else {
                format!("unsupported source format `{raw_fmt}`")
            },
            category: "sources".to_string(),
            code: "invalid_source_format".to_string(),
            ..Default::default()
        })?
    } else {
        charts_rs::SourceFormat::parse(canonical).expect("checked by is_source_chart_type")
    };

    let input: Cow<'_, str> = match value.get("source").or_else(|| value.get("input")) {
        Some(serde_json::Value::String(s)) => Cow::Borrowed(s.as_str()),
        Some(v) if !v.is_null() => Cow::Owned(serde_json::to_string(v)?),
        None | Some(serde_json::Value::Null) => {
            return Err(HttpError {
                message: format!(
                    "source format `{}` requires a `source` (or `input`) field",
                    source_fmt.as_str()
                ),
                category: "sources".to_string(),
                code: "missing_source".to_string(),
                ..Default::default()
            });
        }
        Some(_) => unreachable!(),
    };

    let converted = charts_rs::convert_source_with_limits(source_fmt, &input, limits)?;
    let mut map = value.as_object().cloned().unwrap_or_default();
    map.insert(
        "type".to_string(),
        serde_json::Value::String(converted.language.as_str().to_string()),
    );
    map.insert(
        "source".to_string(),
        serde_json::Value::String(converted.source),
    );
    map.remove("input");
    map.remove("format");
    map.remove("source_format");
    map.entry("allow_links".to_string())
        .or_insert(serde_json::Value::Bool(false));

    Ok((
        converted.language.as_str(),
        Cow::Owned(serde_json::Value::Object(map)),
    ))
}

fn resolve_scaled_dimensions(
    svg: &str,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<(Option<u32>, Option<u32>)> {
    validate_scale(scale)?;
    if (scale - 1.0).abs() <= f32::EPSILON {
        return Ok((None, None));
    }
    let (w, h) = parse_svg_dimensions(svg).ok_or_else(|| {
        HttpError::new_with_category(
            "unable to determine SVG dimensions for scaled rasterization",
            "charts_encoder",
        )
    })?;
    let scaled_w = (w * scale).round();
    let scaled_h = (h * scale).round();
    if !scaled_w.is_finite() || !scaled_h.is_finite() || scaled_w <= 0.0 || scaled_h <= 0.0 {
        return Err(HttpError::new_with_category(
            "scaled raster dimensions must be positive",
            "charts_encoder",
        ));
    }
    if scaled_w > limits.max_canvas_side || scaled_h > limits.max_canvas_side {
        return Err(HttpError {
            message: format!(
                "scaled dimensions ({}x{}) exceed max_canvas_side ({})",
                scaled_w as u32, scaled_h as u32, limits.max_canvas_side
            ),
            category: "charts".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }
    Ok((Some(scaled_w as u32), Some(scaled_h as u32)))
}

pub fn encode_svg(
    svg: &str,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<Bytes> {
    if matches!(format, FormatType::Svg) {
        return Ok(Bytes::from(svg.to_owned()));
    }
    if matches!(format, FormatType::Pdf) {
        validate_scale(scale)?;
        let mut pdf_opts = charts_rs::PdfOptions::default();
        pdf_opts.scale = scale;
        pdf_opts.max_page_size = limits
            .max_canvas_side
            .min(charts_rs::DEFAULT_MAX_PDF_PAGE_SIZE);
        return Ok(Bytes::from(charts_rs::svg_to_pdf_with(svg, &pdf_opts)?));
    }
    let (target_w, target_h) = resolve_scaled_dimensions(svg, scale, limits)?;
    let mut raster_opts = charts_rs::RasterOptions::default();
    raster_opts.width = target_w;
    raster_opts.height = target_h;
    raster_opts.quality = (quality > 0).then_some(quality.min(100));
    let max_side = if limits.max_canvas_side.is_finite() && limits.max_canvas_side > 0.0 {
        limits.max_canvas_side.ceil() as u64
    } else {
        u64::MAX
    };
    raster_opts.max_pixels = max_side.saturating_mul(max_side);

    let data = match format {
        FormatType::Svg | FormatType::Pdf => unreachable!(),
        FormatType::Png => Bytes::from(charts_rs::svg_to_png_with(svg, &raster_opts)?),
        FormatType::Jpeg => Bytes::from(charts_rs::svg_to_jpeg_with(svg, &raster_opts)?),
        FormatType::Webp => Bytes::from(charts_rs::svg_to_webp_with(svg, &raster_opts)?),
        FormatType::Avif => Bytes::from(charts_rs::svg_to_avif_with(svg, &raster_opts)?),
    };
    Ok(data)
}

pub fn encode_svg_owned(
    svg: String,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<Bytes> {
    if matches!(format, FormatType::Svg) {
        return Ok(Bytes::from(svg));
    }
    encode_svg(&svg, format, quality, scale, limits)
}

pub struct RenderedOutput {
    pub bytes: Bytes,
    pub applied_fixes: usize,
    pub auto_font: Option<String>,
}

#[allow(dead_code)]
pub fn render_chart_value(
    chart_type: &str,
    value: &serde_json::Value,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
) -> HttpResult<Bytes> {
    render_chart_value_with_watermark(chart_type, value, format, quality, scale, limits, None)
}

fn render_chart_value_with_watermark(
    chart_type: &str,
    value: &serde_json::Value,
    format: FormatType,
    quality: u8,
    scale: f32,
    limits: &RenderLimits,
    watermark_text: Option<&str>,
) -> HttpResult<Bytes> {
    maps::init_builtin_maps();
    let canonical = normalize_chart_type(chart_type);
    let (target_type, target_value) = resolve_render_target(canonical, value, limits)?;
    let mut svg =
        charts_rs::render_chart_from_value_with_limits(target_type, &target_value, limits)?;
    if let Some(wm) = watermark_text {
        svg = crate::watermark::apply_watermark(&svg, wm);
    }
    encode_svg_owned(svg, format, quality, scale, limits)
}

pub(crate) struct RenderSpec<'a> {
    pub(crate) format: FormatType,
    pub(crate) quality_override: Option<u8>,
    pub(crate) scale: f32,
    pub(crate) limits: &'a RenderLimits,
    pub(crate) repair_override: Option<bool>,
    pub(crate) watermark_text: Option<&'a str>,
    pub(crate) norm_env: &'a NormalizeEnv,
}

pub(crate) fn render_chart_value_with_env(
    chart_type: &str,
    value: &serde_json::Value,
    spec: &RenderSpec<'_>,
) -> HttpResult<RenderedOutput> {
    spec.norm_env.scope(|| {
        maps::init_builtin_maps();
        let canonical = normalize_chart_type(chart_type);
        let (target_type, target_value) = resolve_render_target(canonical, value, spec.limits)?;
        let mut normalized = target_value.into_owned();
        let report = normalize_chart_value_env(
            target_type,
            &mut normalized,
            spec.limits,
            spec.repair_override,
            spec.norm_env,
        )?;
        let quality = spec.quality_override.unwrap_or_else(|| {
            normalized
                .get("quality")
                .and_then(|item| item.as_u64())
                .map(|q| q.min(100) as u8)
                .unwrap_or(0)
        });
        let mut svg =
            charts_rs::render_chart_from_value_with_limits(target_type, &normalized, spec.limits)?;
        if let Some(wm_text) = spec.watermark_text {
            svg = crate::watermark::apply_watermark(&svg, wm_text);
        }
        let bytes = encode_svg_owned(svg, spec.format, quality, spec.scale, spec.limits)?;
        Ok(RenderedOutput {
            bytes,
            applied_fixes: report.applied_fix_count(),
            auto_font: report.auto_font,
        })
    })
}

pub(crate) fn validate_render_input_with_limits(
    params: &[u8],
    query_scale: Option<f32>,
    limits: &RenderLimits,
) -> HttpResult<()> {
    if params.len() > limits.max_json_bytes {
        return Err(HttpError {
            message: format!(
                "JSON payload ({} bytes) exceeds max_json_bytes ({})",
                params.len(),
                limits.max_json_bytes
            ),
            category: "charts".to_string(),
            code: "limit_exceeded".to_string(),
            ..Default::default()
        });
    }
    if let Some(q) = query_scale {
        validate_scale(q)?;
    }
    Ok(())
}

async fn render_bytes_with_env(
    params: Bytes,
    format: FormatType,
    query_scale: Option<f32>,
    limits: RenderLimits,
    repair_override: Option<bool>,
    watermark_text: Option<String>,
    norm_env: NormalizeEnv,
) -> HttpResult<RenderedOutput> {
    validate_render_input_with_limits(&params, query_scale, &limits)?;
    if matches!(format, FormatType::Svg) && params.len() <= 16 * 1024 {
        render_chart_with_options(
            &params,
            format,
            query_scale,
            &limits,
            repair_override,
            watermark_text.as_deref(),
            &norm_env,
        )
    } else {
        tokio::task::spawn_blocking(move || {
            render_chart_with_options(
                &params,
                format,
                query_scale,
                &limits,
                repair_override,
                watermark_text.as_deref(),
                &norm_env,
            )
        })
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))?
    }
}

async fn render_with_env(
    params: Bytes,
    format: FormatType,
    query_scale: Option<f32>,
    limits: RenderLimits,
    repair_override: Option<bool>,
    watermark_text: Option<String>,
    norm_env: NormalizeEnv,
) -> HttpResult<Response> {
    let content_type = HeaderValue::from_static(format.mime());
    let rendered = render_bytes_with_env(
        params,
        format,
        query_scale,
        limits,
        repair_override,
        watermark_text,
        norm_env,
    )
    .await?;
    let mut resp = ([(header::CONTENT_TYPE, content_type)], rendered.bytes).into_response();
    append_normalization_headers(
        resp.headers_mut(),
        rendered.applied_fixes,
        rendered.auto_font.as_deref(),
    );
    Ok(resp)
}

/// 根据json参数生成图表，返回对应格式的数据
#[cfg(test)]
pub fn render_chart(params: &[u8], format: FormatType) -> HttpResult<Bytes> {
    render_chart_with_scale(params, format, None)
}

#[cfg(test)]
pub fn render_chart_with_scale(
    params: &[u8],
    format: FormatType,
    query_scale: Option<f32>,
) -> HttpResult<Bytes> {
    let limits = must_new_render_limits();
    render_chart_with_options(
        params,
        format,
        query_scale,
        &limits,
        None,
        None,
        &NormalizeEnv::Runtime,
    )
    .map(|out| out.bytes)
}

fn render_chart_with_options(
    params: &[u8],
    format: FormatType,
    query_scale: Option<f32>,
    limits: &RenderLimits,
    repair_override: Option<bool>,
    watermark_text: Option<&str>,
    norm_env: &NormalizeEnv,
) -> HttpResult<RenderedOutput> {
    validate_render_input_with_limits(params, query_scale, limits)?;
    let json = std::string::String::from_utf8_lossy(params);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let _ = extract_and_strip_watermark_text(&mut value)?;
    let scale = query_scale.unwrap_or_else(|| body_scale.unwrap_or(DEFAULT_HTTP_SCALE));
    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    if normalize_chart_type(&chart_type) == "markdown_report" {
        return Err(HttpError {
            message: "`markdown_report` is only supported via /api/reports/render or /api/charts/short-links".to_string(),
            category: "charts".to_string(),
            code: "invalid_chart_type".to_string(),
            status: 400,
            extra: None,
        });
    }
    let spec = RenderSpec {
        format,
        quality_override: None,
        scale,
        limits,
        repair_override,
        watermark_text,
        norm_env,
    };
    render_chart_value_with_env(&chart_type, &value, &spec)
}

async fn chart_svg(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Svg, query, req).await
}

async fn chart_pdf(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Pdf, query, req).await
}

async fn chart_png(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Png, query, req).await
}

async fn chart_webp(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Webp, query, req).await
}

async fn chart_avif(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Avif, query, req).await
}

async fn chart_jpeg(
    State(state): State<ControllerState>,
    Query(query): Query<RenderQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    render_from_bdoy(state, FormatType::Jpeg, query, req).await
}

#[derive(Serialize)]
struct ValidateChartResponse {
    valid: bool,
    issues: Vec<charts_rs::ValidationIssue>,
    warnings: Vec<String>,
}

async fn validate_chart_http(
    State(state): State<ControllerState>,
    req: Request<Body>,
) -> HttpResult<Json<ValidateChartResponse>> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "charts", "JSON payload").await?;
    let json = std::string::String::from_utf8_lossy(&buf);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    extract_and_strip_scale(&mut value)?;
    let _ = extract_and_strip_watermark_text(&mut value)?;
    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    let norm_env = state.normalize_env;
    let (issues, warnings) = tokio::task::spawn_blocking(move || -> HttpResult<_> {
        norm_env.scope(|| {
            maps::init_builtin_maps();
            let loaded_fonts = norm_env.loaded_fonts();
            let canonical = normalize_chart_type(&chart_type);
            let (target_type, target_value) = resolve_render_target(canonical, &value, &limits)?;
            let issues =
                charts_rs::validate_chart_json_with_limits(target_type, &target_value, &limits)?;
            let warnings = collect_font_warnings_with_fonts(&target_value, &loaded_fonts);
            Ok((issues, warnings))
        })
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    Ok(Json(ValidateChartResponse {
        valid: issues.is_empty(),
        issues,
        warnings,
    }))
}

#[derive(Deserialize, Default)]
struct ConvertSourceQuery {
    format: Option<String>,
    render: Option<String>,
    scale: Option<f32>,
    theme: Option<String>,
    dark_theme: Option<String>,
    font_family: Option<String>,
    title_text: Option<String>,
    compact: Option<bool>,
    repair: Option<bool>,
    watermark_text: Option<String>,
}

#[derive(Deserialize)]
struct ConvertSourceRequest {
    format: String,
    input: String,
    #[serde(default)]
    render: Option<String>,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    theme: Option<serde_json::Value>,
    #[serde(default)]
    dark_theme: Option<serde_json::Value>,
    #[serde(default)]
    font_family: Option<String>,
    #[serde(default)]
    title_text: Option<String>,
    #[serde(default)]
    compact: Option<bool>,
    #[serde(default)]
    repair: Option<bool>,
    #[serde(default)]
    watermark_text: Option<String>,
}

fn resolve_theme_option(
    query_val: Option<String>,
    body_val: Option<serde_json::Value>,
) -> Option<serde_json::Value> {
    if let Some(q) = query_val.filter(|s| !s.trim().is_empty()) {
        return Some(serde_json::Value::String(q));
    }
    match body_val {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) if s.trim().is_empty() => None,
        Some(other) => Some(other),
    }
}

#[derive(Serialize)]
struct ConvertSourceResponse {
    format: &'static str,
    language: &'static str,
    source: String,
}

async fn convert_source_http(
    State(state): State<ControllerState>,
    Query(query): Query<ConvertSourceQuery>,
    req: Request<Body>,
) -> HttpResult<Response> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "sources", "Input payload").await?;

    let (
        format_str,
        input,
        render_fmt,
        scale_opt,
        theme,
        dark_theme,
        font_family,
        title_text,
        compact,
        repair_opt,
        raw_wm,
    ) = if let Some(q_fmt) = query.format {
        (
            q_fmt,
            std::string::String::from_utf8_lossy(&buf).into_owned(),
            query.render,
            query.scale,
            resolve_theme_option(query.theme, None),
            resolve_theme_option(query.dark_theme, None),
            query.font_family,
            query.title_text,
            query.compact,
            query.repair,
            query.watermark_text,
        )
    } else {
        let payload: ConvertSourceRequest = serde_json::from_slice(&buf)?;
        (
            payload.format,
            payload.input,
            query.render.or(payload.render),
            query.scale.or(payload.scale),
            resolve_theme_option(query.theme, payload.theme),
            resolve_theme_option(query.dark_theme, payload.dark_theme),
            query.font_family.or(payload.font_family),
            query.title_text.or(payload.title_text),
            query.compact.or(payload.compact),
            query.repair.or(payload.repair),
            query.watermark_text.or(payload.watermark_text),
        )
    };

    let custom_wm =
        validate_custom_brand_text(&state.watermark, &tier, raw_wm.as_deref(), "watermark_text")?;

    let source_fmt = charts_rs::SourceFormat::parse(&format_str).ok_or_else(|| HttpError {
        message: format!("unsupported source format `{format_str}`"),
        category: "sources".to_string(),
        code: "invalid_source_format".to_string(),
        ..Default::default()
    })?;

    let limits_for_convert = limits.clone();
    let norm_env_for_convert = state.normalize_env.clone();
    let converted = tokio::task::spawn_blocking(move || {
        norm_env_for_convert.scope(|| {
            charts_rs::convert_source_with_limits(source_fmt, &input, &limits_for_convert)
        })
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    if let Some(raw_fmt) = render_fmt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let out_format = FormatType::from_str_strict(raw_fmt)?;
        let scale = match scale_opt {
            Some(s) => validate_scale(s)?,
            None => DEFAULT_HTTP_SCALE,
        };
        let lang = converted.language.as_str();
        let mut opts = serde_json::Map::new();
        opts.insert(
            "type".to_string(),
            serde_json::Value::String(lang.to_string()),
        );
        opts.insert(
            "source".to_string(),
            serde_json::Value::String(converted.source),
        );
        opts.insert("allow_links".to_string(), serde_json::Value::Bool(false));
        if let Some(t) = theme {
            opts.insert("theme".to_string(), t);
        }
        if let Some(dt) = dark_theme {
            opts.insert("dark_theme".to_string(), dt);
        }
        if let Some(f) = font_family.filter(|s| !s.trim().is_empty()) {
            opts.insert("font_family".to_string(), serde_json::Value::String(f));
        }
        if let Some(title) = title_text.filter(|s| !s.trim().is_empty()) {
            opts.insert("title_text".to_string(), serde_json::Value::String(title));
        }
        if let Some(c) = compact {
            opts.insert("compact".to_string(), serde_json::Value::Bool(c));
        }
        let value = serde_json::Value::Object(opts);
        let norm_env = state.normalize_env;
        let watermark_text =
            custom_wm.or_else(|| effective_watermark_text(&state.watermark, &tier));
        let rendered = tokio::task::spawn_blocking(move || {
            let spec = RenderSpec {
                format: out_format,
                quality_override: Some(0),
                scale,
                limits: &limits,
                repair_override: repair_opt,
                watermark_text: watermark_text.as_deref(),
                norm_env: &norm_env,
            };
            render_chart_value_with_env(lang, &value, &spec)
        })
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;
        let mut resp = (
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_static(out_format.mime()),
            )],
            rendered.bytes,
        )
            .into_response();
        append_normalization_headers(
            resp.headers_mut(),
            rendered.applied_fixes,
            rendered.auto_font.as_deref(),
        );
        return Ok(resp);
    }

    Ok(Json(ConvertSourceResponse {
        format: source_fmt.as_str(),
        language: converted.language.as_str(),
        source: converted.source,
    })
    .into_response())
}

#[derive(Deserialize, Default)]
struct CreateShortLinkQuery {
    format: Option<String>,
    scale: Option<f32>,
    ttl: Option<u64>,
    repair: Option<bool>,
    expose_meta: Option<bool>,
    signed_read: Option<bool>,
    watermark_text: Option<String>,
    short_link_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct CreateSignedUrlQuery {
    format: Option<String>,
    scale: Option<f32>,
    ttl: Option<u64>,
    repair: Option<bool>,
    watermark_text: Option<String>,
}

#[derive(Serialize)]
struct CreateSignedUrlResponse {
    url: String,
    path: String,
    format: String,
    scale: f32,
    expires_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    watermark_text: Option<String>,
}

#[derive(Deserialize, Default)]
struct PreviewShortLinkQuery {
    format: Option<String>,
    scale: Option<f32>,
    exp: Option<String>,
    sig: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct CreateShortLinkResponse {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) url: String,
    pub(crate) format: String,
    pub(crate) scale: f32,
    pub(crate) ttl: Option<u64>,
    pub(crate) expires_at: Option<i64>,
    pub(crate) applied_fixes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) auto_font: Option<String>,
    pub(crate) watermarked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) watermark_text: Option<String>,
    pub(crate) expose_meta: bool,
    pub(crate) signed_read: bool,
    pub(crate) revision: u64,
    pub(crate) is_fixed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) updated: Option<bool>,
}

#[derive(Serialize)]
struct ShortLinkMetaResponse {
    id: String,
    path: String,
    format: String,
    scale: f32,
    options: serde_json::Value,
    created_at: i64,
    expires_at: Option<i64>,
    watermarked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    watermark_text: Option<String>,
    expose_meta: bool,
    signed_read: bool,
    revision: u64,
    is_fixed: bool,
}

fn short_link_not_found() -> HttpError {
    HttpError {
        message: "short link not found or expired".to_string(),
        category: "short_link".to_string(),
        code: "not_found".to_string(),
        status: 404,
        extra: None,
    }
}

fn parse_short_link_id_and_ext(raw: &str) -> (&str, Option<FormatType>) {
    match raw.split_once('.') {
        Some((id, ext)) => (id, FormatType::from_extension(ext)),
        None => (raw, None),
    }
}

pub(crate) fn resolve_request_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty())?;
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|p| *p == "http" || *p == "https")
        .unwrap_or("http");
    Some(format!("{proto}://{host}"))
}

pub(crate) fn build_short_link_url_with_origin(
    base_url: &str,
    origin: Option<&str>,
    path: &str,
) -> String {
    if !base_url.is_empty() {
        return format!("{base_url}{path}");
    }
    if let Some(origin) = origin.filter(|s| !s.is_empty()) {
        return format!("{origin}{path}");
    }
    path.to_string()
}

fn build_short_link_url(base_url: &str, headers: &HeaderMap, path: &str) -> String {
    let origin = resolve_request_origin(headers);
    build_short_link_url_with_origin(base_url, origin.as_deref(), path)
}

fn merge_source_normalization(original: &mut serde_json::Value, normalized: &serde_json::Value) {
    let (Some(orig_obj), Some(norm_obj)) = (original.as_object(), normalized.as_object()) else {
        return;
    };
    let mut updated = serde_json::Map::new();
    for key in ["type", "format", "source_format", "source", "input"] {
        if let Some(val) = orig_obj.get(key) {
            updated.insert(key.to_string(), val.clone());
        }
    }
    for (k, v) in norm_obj {
        if matches!(
            k.as_str(),
            "type" | "format" | "source_format" | "source" | "input"
        ) {
            continue;
        }
        if k == "allow_links" && !orig_obj.contains_key("allow_links") {
            continue;
        }
        updated.insert(k.clone(), v.clone());
    }
    *original = serde_json::Value::Object(updated);
}

pub(crate) struct PersistShortLinkCoreParams<'a> {
    pub(crate) short_links: &'a ShortLinkService,
    pub(crate) pro_keys: &'a ProKeyService,
    pub(crate) watermark: &'a WatermarkConfig,
    pub(crate) normalize_env: &'a NormalizeEnv,
    pub(crate) origin: Option<&'a str>,
    pub(crate) tier: AuthTier,
    pub(crate) short_link_id: Option<&'a str>,
    pub(crate) value: serde_json::Value,
    pub(crate) format: FormatType,
    pub(crate) scale: f32,
    pub(crate) limits: RenderLimits,
    pub(crate) repair_override: Option<bool>,
    pub(crate) ttl: Option<u64>,
    pub(crate) expose_meta: Option<bool>,
    pub(crate) signed_read: bool,
    pub(crate) custom_watermark_text: Option<String>,
}

struct PersistShortLinkParams<'a> {
    state: &'a ControllerState,
    headers: &'a HeaderMap,
    tier: AuthTier,
    short_link_id: Option<&'a str>,
    value: serde_json::Value,
    format: FormatType,
    scale: f32,
    limits: RenderLimits,
    repair_override: Option<bool>,
    ttl: Option<u64>,
    expose_meta: Option<bool>,
    signed_read: bool,
    custom_watermark_text: Option<String>,
}

async fn persist_short_link_from_value(
    params: PersistShortLinkParams<'_>,
) -> HttpResult<CreateShortLinkResponse> {
    let origin = resolve_request_origin(params.headers);
    persist_short_link_core(PersistShortLinkCoreParams {
        short_links: &params.state.short_links,
        pro_keys: &params.state.pro_keys,
        watermark: &params.state.watermark,
        normalize_env: &params.state.normalize_env,
        origin: origin.as_deref(),
        tier: params.tier,
        short_link_id: params.short_link_id,
        value: params.value,
        format: params.format,
        scale: params.scale,
        limits: params.limits,
        repair_override: params.repair_override,
        ttl: params.ttl,
        expose_meta: params.expose_meta,
        signed_read: params.signed_read,
        custom_watermark_text: params.custom_watermark_text,
    })
    .await
}

pub(crate) async fn persist_short_link_core(
    params: PersistShortLinkCoreParams<'_>,
) -> HttpResult<CreateShortLinkResponse> {
    let PersistShortLinkCoreParams {
        short_links,
        pro_keys,
        watermark,
        normalize_env,
        origin,
        tier,
        short_link_id,
        mut value,
        format,
        scale,
        limits,
        repair_override,
        ttl,
        expose_meta,
        signed_read,
        custom_watermark_text,
    } = params;

    let validated_custom_id = match short_link_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => Some(validate_fixed_short_link_id(&tier, id)?),
        None => None,
    };
    short_links.resolve_ttl_for_tier(&tier, ttl)?;
    let watermarked = (!tier.is_pro() && watermark.enabled) || custom_watermark_text.is_some();
    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    if normalize_chart_type(&chart_type) == "markdown_report"
        && let Some(raw_ft_val) = value
            .as_object()
            .and_then(|obj| obj.get("footer_text"))
            .cloned()
        && !raw_ft_val.is_null()
    {
        let raw_ft = raw_ft_val.as_str().ok_or_else(|| HttpError {
            message: "`footer_text` must be a string".to_string(),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        })?;
        let clean_ft = validate_custom_brand_text(watermark, &tier, Some(raw_ft), "footer_text")?;
        if let Some(obj) = value.as_object_mut() {
            match clean_ft {
                Some(ft) => {
                    obj.insert("footer_text".to_string(), serde_json::Value::String(ft));
                }
                None => {
                    obj.remove("footer_text");
                }
            }
        }
    }
    let norm_env = normalize_env.clone();
    let (persisted_value, applied_fixes, auto_font) =
        tokio::task::spawn_blocking(move || -> HttpResult<_> {
            let scope_env = norm_env.clone();
            scope_env.scope(|| {
                maps::init_builtin_maps();
                let canonical = normalize_chart_type(&chart_type);
                if canonical == "markdown_report" {
                    let quality = value
                        .get("quality")
                        .and_then(|item| item.as_u64())
                        .map(|q| q.min(100) as u8)
                        .unwrap_or(0);
                    let mut report_val = value.clone();
                    if let Some(r) = repair_override
                        && let Some(obj) = report_val.as_object_mut()
                    {
                        obj.insert("repair".to_string(), serde_json::json!(r));
                    }
                    let rendered = report::render_markdown_report_from_value(
                        &report_val,
                        format,
                        quality,
                        scale,
                        &limits,
                        None,
                        &norm_env,
                    )?;
                    return Ok((report_val, rendered.applied_fixes, rendered.auto_font));
                }
                let _ = extract_and_strip_watermark_text(&mut value)?;
                let is_source = is_source_chart_type(canonical);
                let (target_type, target_value) =
                    resolve_render_target(canonical, &value, &limits)?;
                let mut normalized = target_value.into_owned();
                let report = normalize_chart_value_env(
                    target_type,
                    &mut normalized,
                    &limits,
                    repair_override,
                    &norm_env,
                )?;
                let issues =
                    charts_rs::validate_chart_json_with_limits(target_type, &normalized, &limits)?;
                if !issues.is_empty() {
                    let messages: Vec<String> = issues
                        .into_iter()
                        .map(|issue| format!("{}: {}", issue.path, issue.message))
                        .collect();
                    return Err(HttpError {
                        message: messages[0].clone(),
                        category: "charts".to_string(),
                        code: "validation_failed".to_string(),
                        extra: Some(messages),
                        ..Default::default()
                    });
                }
                // Trial-render SVG (and check raster scale bounds) before persisting so created links always render.
                let svg = charts_rs::render_chart_from_value_with_limits(
                    target_type,
                    &normalized,
                    &limits,
                )?;
                if !matches!(format, FormatType::Svg) {
                    resolve_scaled_dimensions(&svg, scale, &limits)?;
                }
                if is_source {
                    merge_source_normalization(&mut value, &normalized);
                } else {
                    value = normalized;
                }
                let fixes = report.applied_fix_count();
                Ok((value, fixes, report.auto_font))
            })
        })
        .await
        .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    let store_opts = CreateShortLinkOptions {
        ttl,
        tier,
        watermarked,
        watermark_text: custom_watermark_text,
        expose_meta,
        require_read_sig: signed_read,
    };
    let created = match validated_custom_id {
        Some(custom_id) => {
            short_links
                .upsert_with_options(
                    &custom_id,
                    format.as_str(),
                    scale,
                    persisted_value,
                    store_opts,
                )
                .await?
        }
        None => {
            short_links
                .create_with_options(format.as_str(), scale, persisted_value, store_opts)
                .await?
        }
    };
    let path = if created.require_read_sig {
        let read_exp = created
            .expires_at
            .unwrap_or_else(|| created.created_at + 86_400);
        let secret = short_link_read_secret(&pro_keys.config().master_secret);
        let sig = sign_short_link_read_hmac(&secret, &created.id, read_exp);
        format!("{}?exp={read_exp}&sig={sig}", created.path)
    } else {
        created.path.clone()
    };
    let url = build_short_link_url_with_origin(short_links.base_url(), origin, &path);

    Ok(CreateShortLinkResponse {
        id: created.id,
        path,
        url,
        format: created.format,
        scale: created.scale,
        ttl: created.ttl,
        expires_at: created.expires_at,
        applied_fixes,
        auto_font,
        watermarked: created.watermarked,
        watermark_text: created.watermark_text,
        expose_meta: created.expose_meta,
        signed_read: created.require_read_sig,
        revision: created.revision,
        is_fixed: created.is_fixed,
        updated: created.updated,
    })
}

async fn create_short_link(
    State(state): State<ControllerState>,
    Query(query): Query<CreateShortLinkQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Json<CreateShortLinkResponse>> {
    let format = FormatType::from_str_strict(query.format.as_deref().unwrap_or("svg"))?;
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    if let Some(custom_id) = query
        .short_link_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        validate_fixed_short_link_id(&tier, custom_id)?;
    }
    state.short_links.resolve_ttl_for_tier(&tier, query.ttl)?;
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "charts", "JSON payload").await?;
    let json = std::string::String::from_utf8_lossy(&buf);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let body_wm = extract_and_strip_watermark_text(&mut value)?;
    let custom_wm = validate_custom_brand_text(
        &state.watermark,
        &tier,
        query.watermark_text.as_deref().or(body_wm.as_deref()),
        "watermark_text",
    )?;
    let scale = match query.scale {
        Some(q) => validate_scale(q)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };

    let created = persist_short_link_from_value(PersistShortLinkParams {
        state: &state,
        headers: &headers,
        tier,
        short_link_id: query.short_link_id.as_deref(),
        value,
        format,
        scale,
        limits,
        repair_override: query.repair,
        ttl: query.ttl,
        expose_meta: query.expose_meta,
        signed_read: query.signed_read.unwrap_or(false),
        custom_watermark_text: custom_wm,
    })
    .await?;

    Ok(Json(created))
}

async fn upsert_short_link(
    State(state): State<ControllerState>,
    Path(raw_id): Path<String>,
    Query(query): Query<CreateShortLinkQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Json<CreateShortLinkResponse>> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let id = validate_fixed_short_link_id(&tier, &raw_id)?;
    let format = FormatType::from_str_strict(query.format.as_deref().unwrap_or("svg"))?;
    state.short_links.resolve_ttl_for_tier(&tier, query.ttl)?;
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "charts", "JSON payload").await?;
    let json = std::string::String::from_utf8_lossy(&buf);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let body_wm = extract_and_strip_watermark_text(&mut value)?;
    let custom_wm = validate_custom_brand_text(
        &state.watermark,
        &tier,
        query.watermark_text.as_deref().or(body_wm.as_deref()),
        "watermark_text",
    )?;
    let scale = match query.scale {
        Some(q) => validate_scale(q)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };

    let created = persist_short_link_from_value(PersistShortLinkParams {
        state: &state,
        headers: &headers,
        tier,
        short_link_id: Some(&id),
        value,
        format,
        scale,
        limits,
        repair_override: query.repair,
        ttl: query.ttl,
        expose_meta: query.expose_meta,
        signed_read: query.signed_read.unwrap_or(false),
        custom_watermark_text: custom_wm,
    })
    .await?;

    Ok(Json(created))
}

#[derive(Serialize)]
struct PresetListResponse {
    presets: Vec<template::presets::PresetSummary>,
}

async fn get_presets() -> Json<PresetListResponse> {
    Json(PresetListResponse {
        presets: template::presets::list_presets(),
    })
}

async fn get_preset_detail(
    Path(name): Path<String>,
) -> HttpResult<Json<template::presets::ReportPreset>> {
    let preset = template::presets::get_preset(&name).ok_or_else(|| HttpError {
        message: format!("preset `{}` not found", name.trim()),
        category: "template".to_string(),
        code: "preset_not_found".to_string(),
        status: 404,
        extra: None,
    })?;
    Ok(Json(preset))
}

fn default_empty_data() -> serde_json::Value {
    serde_json::Value::Object(Default::default())
}

#[derive(Deserialize)]
struct RenderTemplateRequest {
    #[serde(default)]
    preset: Option<String>,
    #[serde(default)]
    template: Option<serde_json::Value>,
    #[serde(default = "default_empty_data")]
    data: serde_json::Value,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    quality: Option<u8>,
    #[serde(default)]
    repair: Option<bool>,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    short_link_id: Option<String>,
    #[serde(default)]
    ttl: Option<u64>,
    #[serde(default)]
    signed_read: Option<bool>,
    #[serde(default)]
    expose_meta: Option<bool>,
    #[serde(default)]
    watermark_text: Option<String>,
    #[serde(default)]
    footer_text: Option<String>,
}

async fn render_template_http(
    State(state): State<ControllerState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Response> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf = read_http_body_with_limit(req, limits.max_json_bytes, "template", "Template payload")
        .await?;
    let payload: RenderTemplateRequest = serde_json::from_slice(&buf)?;

    let preset_name = payload
        .preset
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let spec = match (preset_name, payload.template) {
        (Some(name), None) => {
            template::presets::get_preset(name)
                .ok_or_else(|| HttpError {
                    message: format!("preset `{name}` not found"),
                    category: "template".to_string(),
                    code: "preset_not_found".to_string(),
                    status: 404,
                    extra: None,
                })?
                .template
        }
        (None, Some(tpl_val)) => match tpl_val {
            serde_json::Value::Object(_) => TemplateSpec::ChartJson(tpl_val),
            serde_json::Value::String(s) => TemplateSpec::Markdown(s),
            _ => {
                return Err(HttpError {
                    message: "`template` must be a Chart JSON object or Markdown string"
                        .to_string(),
                    category: "template".to_string(),
                    code: "invalid_template".to_string(),
                    status: 400,
                    extra: None,
                });
            }
        },
        _ => {
            return Err(HttpError {
                message: "exactly one of `preset` or `template` must be provided".to_string(),
                category: "template".to_string(),
                code: "invalid_template_request".to_string(),
                status: 400,
                extra: None,
            });
        }
    };

    let explicit_output = payload
        .output
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref mode) = explicit_output
        && mode != "binary"
        && mode != "short_link"
    {
        return Err(HttpError {
            message: format!("unsupported output `{mode}`; expected `binary` or `short_link`"),
            category: "template".to_string(),
            code: "invalid_output".to_string(),
            status: 400,
            extra: None,
        });
    }
    let clean_short_link_id = payload
        .short_link_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref id) = clean_short_link_id {
        if explicit_output.as_deref() == Some("binary") {
            return Err(HttpError {
                message: "cannot combine output=binary with short_link_id".to_string(),
                category: "template".to_string(),
                code: "invalid_output".to_string(),
                status: 400,
                extra: None,
            });
        }
        validate_fixed_short_link_id(&tier, id)?;
    }
    let output_mode = if clean_short_link_id.is_some() {
        "short_link".to_string()
    } else {
        explicit_output.unwrap_or_else(|| "binary".to_string())
    };

    let custom_wm = validate_custom_brand_text(
        &state.watermark,
        &tier,
        payload.watermark_text.as_deref(),
        "watermark_text",
    )?;
    let custom_footer = validate_custom_brand_text(
        &state.watermark,
        &tier,
        payload.footer_text.as_deref(),
        "footer_text",
    )?;

    let default_fmt = match spec {
        TemplateSpec::Markdown(_) => "pdf",
        TemplateSpec::ChartJson(_) => "png",
    };
    let format = FormatType::from_str_strict(payload.format.as_deref().unwrap_or(default_fmt))?;

    let mut bound = match spec {
        TemplateSpec::ChartJson(tpl) => template::bind_chart_template(&tpl, &payload.data)?,
        TemplateSpec::Markdown(md_tpl) => {
            let bound_md = template::bind_markdown_template(&md_tpl, &payload.data)?;
            let scale = match payload.scale {
                Some(s) => validate_scale(s)?,
                None => DEFAULT_HTTP_SCALE,
            };
            return execute_markdown_report_http(MarkdownReportExecParams {
                state: &state,
                headers: &headers,
                tier,
                limits,
                markdown: bound_md,
                title: None,
                theme: None,
                font_family: None,
                format,
                scale,
                quality: payload.quality.unwrap_or(0).min(100),
                repair_override: payload.repair,
                output_mode: &output_mode,
                short_link_id: clean_short_link_id,
                ttl: payload.ttl,
                expose_meta: payload.expose_meta,
                signed_read: payload.signed_read.unwrap_or(false),
                custom_watermark_text: custom_wm,
                custom_footer_text: custom_footer,
            })
            .await;
        }
    };

    if custom_footer.is_some() {
        return Err(HttpError {
            message: "`footer_text` is only supported for Markdown report templates; use `watermark_text` for charts".to_string(),
            category: "charts".to_string(),
            code: "invalid_brand_text".to_string(),
            status: 400,
            extra: None,
        });
    }
    let tpl_wm = extract_and_strip_watermark_text(&mut bound)?;
    let custom_wm = if custom_wm.is_some() {
        custom_wm
    } else {
        validate_custom_brand_text(&state.watermark, &tier, tpl_wm.as_deref(), "watermark_text")?
    };

    let body_scale = extract_and_strip_scale(&mut bound)?;
    let scale = match payload.scale {
        Some(s) => validate_scale(s)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };
    if let Some(q) = payload.quality
        && let Some(obj) = bound.as_object_mut()
    {
        obj.insert("quality".to_string(), serde_json::json!(q.min(100)));
    }
    let bound_bytes = serde_json::to_vec(&bound)?;
    validate_render_input_with_limits(&bound_bytes, Some(scale), &limits)?;

    if output_mode == "short_link" {
        let created = persist_short_link_from_value(PersistShortLinkParams {
            state: &state,
            headers: &headers,
            tier,
            short_link_id: clean_short_link_id.as_deref(),
            value: bound,
            format,
            scale,
            limits,
            repair_override: payload.repair,
            ttl: payload.ttl,
            expose_meta: payload.expose_meta,
            signed_read: payload.signed_read.unwrap_or(false),
            custom_watermark_text: custom_wm,
        })
        .await?;
        return Ok(Json(created).into_response());
    }

    let chart_type = bound
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let quality_override = payload.quality.map(|q| q.min(100));
    let repair_override = payload.repair;
    let watermark_text = custom_wm.or_else(|| effective_watermark_text(&state.watermark, &tier));
    let norm_env = state.normalize_env;
    let rendered = tokio::task::spawn_blocking(move || {
        let spec = RenderSpec {
            format,
            quality_override,
            scale,
            limits: &limits,
            repair_override,
            watermark_text: watermark_text.as_deref(),
            norm_env: &norm_env,
        };
        render_chart_value_with_env(&chart_type, &bound, &spec)
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    let mut resp = (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static(format.mime()),
        )],
        rendered.bytes,
    )
        .into_response();
    append_normalization_headers(
        resp.headers_mut(),
        rendered.applied_fixes,
        rendered.auto_font.as_deref(),
    );
    Ok(resp)
}

#[derive(Deserialize, Default)]
struct RenderReportQuery {
    title: Option<String>,
    theme: Option<String>,
    font_family: Option<String>,
    format: Option<String>,
    scale: Option<f32>,
    quality: Option<u8>,
    repair: Option<bool>,
    output: Option<String>,
    short_link_id: Option<String>,
    ttl: Option<u64>,
    signed_read: Option<bool>,
    expose_meta: Option<bool>,
    watermark_text: Option<String>,
    footer_text: Option<String>,
}

#[derive(Deserialize)]
struct RenderReportRequest {
    markdown: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    font_family: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    scale: Option<f32>,
    #[serde(default)]
    quality: Option<u8>,
    #[serde(default)]
    repair: Option<bool>,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    short_link_id: Option<String>,
    #[serde(default)]
    ttl: Option<u64>,
    #[serde(default)]
    signed_read: Option<bool>,
    #[serde(default)]
    expose_meta: Option<bool>,
    #[serde(default)]
    watermark_text: Option<String>,
    #[serde(default)]
    footer_text: Option<String>,
}

struct MarkdownReportExecParams<'a> {
    state: &'a ControllerState,
    headers: &'a HeaderMap,
    tier: AuthTier,
    limits: RenderLimits,
    markdown: String,
    title: Option<String>,
    theme: Option<String>,
    font_family: Option<String>,
    format: FormatType,
    scale: f32,
    quality: u8,
    repair_override: Option<bool>,
    output_mode: &'a str,
    short_link_id: Option<String>,
    ttl: Option<u64>,
    expose_meta: Option<bool>,
    signed_read: bool,
    custom_watermark_text: Option<String>,
    custom_footer_text: Option<String>,
}

async fn execute_markdown_report_http(
    params: MarkdownReportExecParams<'_>,
) -> HttpResult<Response> {
    let MarkdownReportExecParams {
        state,
        headers,
        tier,
        limits,
        markdown,
        title,
        theme,
        font_family,
        format,
        scale,
        quality,
        repair_override,
        output_mode,
        short_link_id,
        ttl,
        expose_meta,
        signed_read,
        custom_watermark_text,
        custom_footer_text,
    } = params;

    if output_mode == "short_link" {
        let mut obj = serde_json::Map::new();
        obj.insert("type".to_string(), serde_json::json!("markdown_report"));
        obj.insert("markdown".to_string(), serde_json::Value::String(markdown));
        if let Some(t) = title
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            obj.insert("title".to_string(), serde_json::Value::String(t));
        }
        if let Some(th) = theme
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            obj.insert("theme".to_string(), serde_json::Value::String(th));
        }
        if let Some(ff) = font_family
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            obj.insert("font_family".to_string(), serde_json::Value::String(ff));
        }
        if let Some(ft) = custom_footer_text {
            obj.insert("footer_text".to_string(), serde_json::Value::String(ft));
        }
        if let Some(r) = repair_override {
            obj.insert("repair".to_string(), serde_json::json!(r));
        }
        obj.insert("quality".to_string(), serde_json::json!(quality.min(100)));

        let created = persist_short_link_from_value(PersistShortLinkParams {
            state,
            headers,
            tier,
            short_link_id: short_link_id.as_deref(),
            value: serde_json::Value::Object(obj),
            format,
            scale,
            limits,
            repair_override,
            ttl,
            expose_meta,
            signed_read,
            custom_watermark_text,
        })
        .await?;
        return Ok(Json(created).into_response());
    }

    let watermark_text =
        custom_watermark_text.or_else(|| effective_watermark_text(&state.watermark, &tier));
    let norm_env = state.normalize_env.clone();
    let repair = repair_override.unwrap_or_else(|| norm_env.config().default_repair);
    let rendered = tokio::task::spawn_blocking(move || {
        report::render_markdown_report(
            &ReportRenderRequest {
                markdown: &markdown,
                title: title.as_deref(),
                theme: theme.as_deref(),
                font_family: font_family.as_deref(),
                format,
                quality: quality.min(100),
                scale,
                repair,
                watermark_text: watermark_text.as_deref(),
                footer_text: custom_footer_text.as_deref(),
            },
            &limits,
            &norm_env,
        )
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    let mut resp = (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static(format.mime()),
        )],
        rendered.bytes,
    )
        .into_response();
    append_normalization_headers(
        resp.headers_mut(),
        rendered.applied_fixes,
        rendered.auto_font.as_deref(),
    );
    if matches!(format, FormatType::Pdf)
        && let Ok(val) = HeaderValue::from_str(&rendered.page_count.to_string())
    {
        resp.headers_mut()
            .insert(HeaderName::from_static("x-charts-page-count"), val);
    }
    Ok(resp)
}

async fn render_report_http(
    State(state): State<ControllerState>,
    Query(query): Query<RenderReportQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Response> {
    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let is_raw_markdown = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            let lower = ct.to_ascii_lowercase();
            lower.starts_with("text/markdown") || lower.starts_with("text/plain")
        });
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "report", "Report payload").await?;

    let (
        markdown,
        title,
        theme,
        font_family,
        format_raw,
        scale_opt,
        quality,
        repair_override,
        output_raw,
        short_link_id_raw,
        ttl,
        signed_read,
        expose_meta,
        raw_wm,
        raw_footer,
    ) = if is_raw_markdown {
        let md = std::string::String::from_utf8(buf.to_vec()).map_err(|err| HttpError {
            message: format!("invalid UTF-8 markdown payload: {err}"),
            category: "report".to_string(),
            code: "invalid_utf8".to_string(),
            status: 400,
            extra: None,
        })?;
        (
            md,
            query.title,
            query.theme,
            query.font_family,
            query.format,
            query.scale,
            query.quality.unwrap_or(0),
            query.repair,
            query.output,
            query.short_link_id,
            query.ttl,
            query.signed_read.unwrap_or(false),
            query.expose_meta,
            query.watermark_text,
            query.footer_text,
        )
    } else {
        let payload: RenderReportRequest = serde_json::from_slice(&buf)?;
        (
            payload.markdown,
            payload.title.or(query.title),
            payload.theme.or(query.theme),
            payload.font_family.or(query.font_family),
            payload.format.or(query.format),
            payload.scale.or(query.scale),
            payload.quality.or(query.quality).unwrap_or(0),
            payload.repair.or(query.repair),
            payload.output.or(query.output),
            payload.short_link_id.or(query.short_link_id),
            payload.ttl.or(query.ttl),
            payload.signed_read.or(query.signed_read).unwrap_or(false),
            payload.expose_meta.or(query.expose_meta),
            payload.watermark_text.or(query.watermark_text),
            payload.footer_text.or(query.footer_text),
        )
    };

    let explicit_output = output_raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref mode) = explicit_output
        && mode != "binary"
        && mode != "short_link"
    {
        return Err(HttpError {
            message: format!("unsupported output `{mode}`; expected `binary` or `short_link`"),
            category: "report".to_string(),
            code: "invalid_output".to_string(),
            status: 400,
            extra: None,
        });
    }
    let clean_short_link_id = short_link_id_raw
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref id) = clean_short_link_id {
        if explicit_output.as_deref() == Some("binary") {
            return Err(HttpError {
                message: "cannot combine output=binary with short_link_id".to_string(),
                category: "report".to_string(),
                code: "invalid_output".to_string(),
                status: 400,
                extra: None,
            });
        }
        validate_fixed_short_link_id(&tier, id)?;
    }
    let output_mode = if clean_short_link_id.is_some() {
        "short_link".to_string()
    } else {
        explicit_output.unwrap_or_else(|| "binary".to_string())
    };

    let custom_wm =
        validate_custom_brand_text(&state.watermark, &tier, raw_wm.as_deref(), "watermark_text")?;
    let custom_footer = validate_custom_brand_text(
        &state.watermark,
        &tier,
        raw_footer.as_deref(),
        "footer_text",
    )?;

    let format = FormatType::from_str_strict(format_raw.as_deref().unwrap_or("pdf"))?;
    let scale = match scale_opt {
        Some(s) => validate_scale(s)?,
        None => DEFAULT_HTTP_SCALE,
    };

    execute_markdown_report_http(MarkdownReportExecParams {
        state: &state,
        headers: &headers,
        tier,
        limits,
        markdown,
        title,
        theme,
        font_family,
        format,
        scale,
        quality,
        repair_override,
        output_mode: &output_mode,
        short_link_id: clean_short_link_id,
        ttl,
        expose_meta,
        signed_read,
        custom_watermark_text: custom_wm,
        custom_footer_text: custom_footer,
    })
    .await
}

async fn create_signed_url(
    State(state): State<ControllerState>,
    Query(query): Query<CreateSignedUrlQuery>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Json<CreateSignedUrlResponse>> {
    const DEFAULT_SIGNED_URL_TTL_SECS: u64 = 86_400;

    let tier = req
        .extensions()
        .get::<AuthTier>()
        .cloned()
        .unwrap_or(AuthTier::Free);
    let key_id = match &tier {
        AuthTier::Pro { key_id } => key_id.clone(),
        AuthTier::Free => {
            return Err(HttpError {
                message: "valid Pro Key required to create signed URLs".to_string(),
                category: "auth".to_string(),
                code: "pro_key_required".to_string(),
                status: 401,
                extra: None,
            });
        }
    };

    let format = FormatType::from_str_strict(query.format.as_deref().unwrap_or("svg"))?;
    let ttl_secs = match query.ttl {
        Some(0) => {
            return Err(HttpError {
                message: "ttl must be greater than 0".to_string(),
                category: "signed_url".to_string(),
                code: "invalid_ttl".to_string(),
                status: 400,
                extra: None,
            });
        }
        Some(val) => val,
        None => DEFAULT_SIGNED_URL_TTL_SECS,
    };

    let limits = render_limits_for_tier(&tier, state.pro_keys.config());
    let buf =
        read_http_body_with_limit(req, limits.max_json_bytes, "charts", "JSON payload").await?;
    let json = std::string::String::from_utf8_lossy(&buf);
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    let body_scale = extract_and_strip_scale(&mut value)?;
    let body_wm = extract_and_strip_watermark_text(&mut value)?;
    let custom_wm = validate_custom_brand_text(
        &state.watermark,
        &tier,
        query.watermark_text.as_deref().or(body_wm.as_deref()),
        "watermark_text",
    )?;
    let scale = match query.scale {
        Some(q) => validate_scale(q)?,
        None => body_scale.unwrap_or(DEFAULT_HTTP_SCALE),
    };

    let repair = query
        .repair
        .unwrap_or(state.normalize_env.config().default_repair);
    let chart_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or_default()
        .to_string();
    let norm_env = state.normalize_env;
    let limits_for_render = limits.clone();
    let canonical_value = tokio::task::spawn_blocking(move || -> HttpResult<serde_json::Value> {
        let scope_env = norm_env.clone();
        scope_env.scope(|| {
            maps::init_builtin_maps();
            let canonical = normalize_chart_type(&chart_type);
            let (target_type, target_value) =
                resolve_render_target(canonical, &value, &limits_for_render)?;
            let mut normalized = target_value.into_owned();
            normalize_chart_value_env(
                target_type,
                &mut normalized,
                &limits_for_render,
                Some(repair),
                &norm_env,
            )?;
            let issues = charts_rs::validate_chart_json_with_limits(
                target_type,
                &normalized,
                &limits_for_render,
            )?;
            if !issues.is_empty() {
                let messages: Vec<String> = issues
                    .into_iter()
                    .map(|issue| format!("{}: {}", issue.path, issue.message))
                    .collect();
                return Err(HttpError {
                    message: messages[0].clone(),
                    category: "charts".to_string(),
                    code: "validation_failed".to_string(),
                    extra: Some(messages),
                    ..Default::default()
                });
            }
            let svg = charts_rs::render_chart_from_value_with_limits(
                target_type,
                &normalized,
                &limits_for_render,
            )?;
            if !matches!(format, FormatType::Svg) {
                resolve_scaled_dimensions(&svg, scale, &limits_for_render)?;
            }
            Ok(normalized)
        })
    })
    .await
    .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??;

    let canonical_opts = serde_json::to_string(&canonical_value)?;
    validate_render_input_with_limits(canonical_opts.as_bytes(), Some(scale), &limits)?;

    let (signing_secret, key_expires_at) = state.pro_keys.active_signing_secret(&key_id).await?;
    let now = Timestamp::now().as_second();
    let delta = i64::try_from(ttl_secs).unwrap_or(i64::MAX / 2);
    let requested_exp = now.saturating_add(delta);
    let expires_at = match key_expires_at {
        Some(key_exp) => {
            if key_exp <= now {
                return Err(HttpError::from(ProKeyAuthError::Expired));
            }
            requested_exp.min(key_exp)
        }
        None => requested_exp,
    };

    let sig = sign_url_hmac_with_wm(
        &signing_secret,
        &canonical_opts,
        format.as_str(),
        scale,
        repair,
        expires_at,
        custom_wm.as_deref(),
    );
    let wm_query = custom_wm
        .as_deref()
        .map(|wm| format!("&wm={}", urlencoding::encode(wm)))
        .unwrap_or_default();
    let path = format!(
        "/api/charts?opts={}&format={}&scale={}&repair={}{}&pk={}&exp={}&sig={}",
        urlencoding::encode(&canonical_opts),
        urlencoding::encode(format.as_str()),
        scale,
        repair,
        wm_query,
        urlencoding::encode(&key_id),
        expires_at,
        sig,
    );
    let url = build_short_link_url(state.short_links.base_url(), &headers, &path);

    Ok(Json(CreateSignedUrlResponse {
        url,
        path,
        format: format.as_str().to_string(),
        scale,
        expires_at,
        watermark_text: custom_wm,
    }))
}

async fn get_short_link_meta(
    State(state): State<ControllerState>,
    tier: Option<Extension<AuthTier>>,
    Path(raw_id): Path<String>,
) -> HttpResult<Json<ShortLinkMetaResponse>> {
    let (clean_id, ext_format) = parse_short_link_id_and_ext(&raw_id);
    let record = state
        .short_links
        .get(clean_id)
        .await?
        .ok_or_else(short_link_not_found)?;
    if !record.expose_meta {
        let is_owner = matches!(
            (tier.as_ref().map(|Extension(t)| t), &record.owner_key_id),
            (Some(AuthTier::Pro { key_id }), Some(owner))
                if constant_time_eq(key_id.as_bytes(), owner.as_bytes())
        );
        if !is_owner {
            return Err(HttpError {
                message: "short link metadata is private".to_string(),
                category: "short_link".to_string(),
                code: "short_link_meta_private".to_string(),
                status: 403,
                extra: None,
            });
        }
    }
    let format = ext_format
        .map(|fmt| fmt.as_str().to_string())
        .unwrap_or(record.format);
    Ok(Json(ShortLinkMetaResponse {
        path: format!("/s/{clean_id}"),
        id: clean_id.to_string(),
        format,
        scale: record.scale,
        options: record.options,
        created_at: record.created_at,
        expires_at: record.expires_at,
        watermarked: record.watermarked,
        watermark_text: record.watermark_text,
        expose_meta: record.expose_meta,
        signed_read: record.require_read_sig,
        revision: record.revision,
        is_fixed: record.is_fixed,
    }))
}

async fn preview_short_link(
    State(state): State<ControllerState>,
    Path(raw_id): Path<String>,
    Query(query): Query<PreviewShortLinkQuery>,
    headers: HeaderMap,
) -> HttpResult<Response> {
    let (id, ext_format) = parse_short_link_id_and_ext(&raw_id);
    let record = state
        .short_links
        .get_arc(id)
        .await?
        .ok_or_else(short_link_not_found)?;
    let verified_read_exp = if record.require_read_sig {
        let raw_exp = query
            .exp
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                signed_url_error(
                    "signed read token `exp` required for this short link",
                    "invalid_signature",
                    403,
                )
            })?;
        let read_exp: i64 = raw_exp.parse().map_err(|_| {
            signed_url_error(
                "invalid signed read `exp` timestamp",
                "invalid_signature",
                403,
            )
        })?;
        let sig = query
            .sig
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                signed_url_error(
                    "signed read token `sig` required for this short link",
                    "invalid_signature",
                    403,
                )
            })?;
        let secret = short_link_read_secret(&state.pro_keys.config().master_secret);
        if !verify_short_link_read_hmac(&secret, sig, id, read_exp) {
            return Err(signed_url_error(
                "invalid short-link read signature",
                "invalid_signature",
                403,
            ));
        }
        if Timestamp::now().as_second() >= read_exp {
            return Err(signed_url_error(
                "short-link read signature has expired",
                "expired_signature",
                403,
            ));
        }
        Some(read_exp)
    } else {
        None
    };

    let format = match query
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => FormatType::from_str_strict(raw)?,
        None => match ext_format {
            Some(fmt) => fmt,
            None => FormatType::from_str_strict(&record.format)?,
        },
    };
    let scale = match query.scale {
        Some(s) => validate_scale(s)?,
        None => record.scale,
    };
    let effective_exp = match (record.expires_at, verified_read_exp) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    let cache_control = if record.is_fixed {
        let max_age = effective_exp
            .map(|exp| (exp - Timestamp::now().as_second()).clamp(1, 60))
            .unwrap_or(60);
        HeaderValue::from_str(&format!("public, max-age={max_age}, must-revalidate"))
            .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60, must-revalidate"))
    } else {
        match effective_exp {
            None => HeaderValue::from_static("public, max-age=86400, s-maxage=604800, immutable"),
            Some(exp) => {
                let remaining_ttl = (exp - Timestamp::now().as_second()).clamp(1, 86_400);
                HeaderValue::from_str(&format!("public, max-age={remaining_ttl}"))
                    .unwrap_or_else(|_| HeaderValue::from_static("public, max-age=60"))
            }
        }
    };

    maps::init_builtin_maps();
    let watermark_text = if let Some(custom) = record
        .watermark_text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom.to_string())
    } else if record.watermarked && state.watermark.enabled {
        let trimmed = state.watermark.text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    } else {
        None
    };
    let cache_key = state.normalize_env.scope(|| {
        cache::short_link_key_with_revision(
            id,
            record.created_at,
            record.revision,
            format,
            scale,
            watermark_text.as_deref(),
        )
    });
    let etag = cache::etag_from_digest(&cache_key);
    if cache::matches_if_none_match(&headers, &etag) {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, etag), (header::CACHE_CONTROL, cache_control)],
        )
            .into_response());
    }

    let pro_max_json_bytes = state.pro_keys.config().pro_max_json_bytes;
    let norm_env = state.normalize_env.clone();
    let render_fn = move || {
        let scope_env = norm_env.clone();
        scope_env.scope(|| {
            let mut limits = must_new_render_limits();
            limits.max_json_bytes = limits.max_json_bytes.max(pro_max_json_bytes);
            let chart_type = record
                .options
                .get("type")
                .and_then(|item| item.as_str())
                .unwrap_or_default();
            let quality: u8 = record
                .options
                .get("quality")
                .and_then(|item| item.as_u64())
                .map(|q| q.min(100) as u8)
                .unwrap_or(0);
            if chart_type == "markdown_report" {
                return report::render_markdown_report_from_value(
                    &record.options,
                    format,
                    quality,
                    scale,
                    &limits,
                    watermark_text.as_deref(),
                    &norm_env,
                )
                .map(|res| res.bytes);
            }
            render_chart_value_with_watermark(
                chart_type,
                &record.options,
                format,
                quality,
                scale,
                &limits,
                watermark_text.as_deref(),
            )
        })
    };
    let data = if matches!(format, FormatType::Svg) {
        render_fn()?
    } else {
        tokio::task::spawn_blocking(render_fn)
            .await
            .map_err(|err| HttpError::new_with_category(&err.to_string(), "render_task"))??
    };

    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static(format.mime()),
            ),
            (header::CACHE_CONTROL, cache_control),
            (header::ETAG, etag),
        ],
        data,
    )
        .into_response())
}

#[derive(Deserialize)]
struct AdminProKeyRequest {
    action: String,
    #[serde(default)]
    key_id: Option<String>,
    #[serde(default)]
    pro_key: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    days: Option<i64>,
    #[serde(default)]
    label: Option<String>,
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    if raw.len() < 7 || !raw[..6].eq_ignore_ascii_case("bearer") {
        return None;
    }
    let after = &raw[6..];
    if !after.starts_with(char::is_whitespace) {
        return None;
    }
    let token = after.trim();
    (!token.is_empty()).then_some(token)
}

async fn admin_pro_keys(
    State(state): State<ControllerState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Response> {
    let admin_token = state.pro_keys.config().admin_token.trim();
    if admin_token.is_empty() {
        return Err(HttpError {
            message: "admin pro-key endpoint is not configured".to_string(),
            category: "pro_key".to_string(),
            code: "not_found".to_string(),
            status: 404,
            extra: None,
        });
    }

    let provided = extract_bearer_token(&headers).ok_or_else(|| HttpError {
        message: "missing or invalid Authorization Bearer token".to_string(),
        category: "auth".to_string(),
        code: "unauthorized".to_string(),
        status: 401,
        extra: None,
    })?;

    if !constant_time_eq(provided.as_bytes(), admin_token.as_bytes()) {
        return Err(HttpError {
            message: "invalid admin token".to_string(),
            category: "auth".to_string(),
            code: "forbidden".to_string(),
            status: 403,
            extra: None,
        });
    }

    let buf = read_http_body_with_limit(req, 64 * 1024, "pro_key", "Admin payload").await?;
    let payload: AdminProKeyRequest = serde_json::from_slice(&buf)?;
    let action = payload.action.trim().to_ascii_lowercase();

    match action.as_str() {
        "issue" => {
            let days = payload.days.ok_or_else(|| {
                HttpError::new_with_category("`days` is required for `issue`", "pro_key")
            })?;
            let issued = state
                .pro_keys
                .issue(
                    payload.key_id.as_deref(),
                    payload.label.as_deref().unwrap_or(""),
                    days,
                )
                .await?;
            Ok(Json(issued).into_response())
        }
        "extend" => {
            let target = payload
                .key_id
                .as_deref()
                .or(payload.pro_key.as_deref())
                .or(payload.key.as_deref())
                .ok_or_else(|| {
                    HttpError::new_with_category(
                        "`key_id` or `pro_key` is required for `extend`",
                        "pro_key",
                    )
                })?;
            let days = payload.days.ok_or_else(|| {
                HttpError::new_with_category("`days` is required for `extend`", "pro_key")
            })?;
            let updated = state.pro_keys.extend(target, days).await?;
            Ok(Json(updated).into_response())
        }
        "revoke" => {
            let target = payload
                .key_id
                .as_deref()
                .or(payload.pro_key.as_deref())
                .or(payload.key.as_deref())
                .ok_or_else(|| {
                    HttpError::new_with_category(
                        "`key_id` or `pro_key` is required for `revoke`",
                        "pro_key",
                    )
                })?;
            let updated = state.pro_keys.revoke(target).await?;
            Ok(Json(updated).into_response())
        }
        "inspect" => {
            if let Some(raw_key) = payload.pro_key.as_deref().or(payload.key.as_deref()) {
                let info = state.pro_keys.inspect_key(raw_key).await?;
                Ok(Json(info).into_response())
            } else if let Some(key_id) = payload.key_id.as_deref() {
                let info = state.pro_keys.inspect_by_id(key_id).await?;
                Ok(Json(info).into_response())
            } else {
                Err(HttpError::new_with_category(
                    "`pro_key`, `key`, or `key_id` is required for `inspect`",
                    "pro_key",
                ))
            }
        }
        other => Err(HttpError {
            message: format!(
                "unsupported admin action `{other}`; expected issue, extend, revoke, or inspect"
            ),
            category: "pro_key".to_string(),
            code: "invalid_action".to_string(),
            ..Default::default()
        }),
    }
}

async fn sponsor_webhook(
    State(state): State<ControllerState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> HttpResult<Response> {
    let webhook_secret = state.pro_keys.config().webhook_secret.trim().to_string();
    if webhook_secret.is_empty() {
        return Err(HttpError {
            message: "sponsor webhook endpoint is not configured".to_string(),
            category: "webhook".to_string(),
            code: "not_found".to_string(),
            status: 404,
            extra: None,
        });
    }

    let sig_header = headers
        .get("x-webhook-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let buf = read_http_body_with_limit(req, 256 * 1024, "webhook", "Webhook payload").await?;
    if !verify_webhook_signature(&webhook_secret, &sig_header, &buf) {
        return Err(HttpError {
            message: "invalid webhook signature".to_string(),
            category: "webhook".to_string(),
            code: "invalid_signature".to_string(),
            status: 401,
            extra: None,
        });
    }

    let payload: serde_json::Value = serde_json::from_slice(&buf)?;
    let event = parse_sponsor_webhook(&payload).map_err(|msg| HttpError {
        message: msg,
        category: "webhook".to_string(),
        code: "invalid_webhook_payload".to_string(),
        ..Default::default()
    })?;

    match event.action {
        WebhookAction::IssueOrExtend { days } => {
            let (issued, created) = state
                .pro_keys
                .issue_or_extend_webhook(&event.provider, &event.external_id, &event.label, days)
                .await?;
            Ok(Json(serde_json::json!({
                "ok": true,
                "provider": event.provider,
                "action": if created { "issued" } else { "extended" },
                "key_id": issued.key_id,
                "pro_key": issued.pro_key,
                "signing_secret": issued.signing_secret,
                "expires_at": issued.expires_at,
                "label": issued.label,
            }))
            .into_response())
        }
        WebhookAction::Revoke => {
            let revoked = state
                .pro_keys
                .revoke_webhook(&event.provider, &event.external_id)
                .await?;
            Ok(Json(serde_json::json!({
                "ok": true,
                "provider": event.provider,
                "action": if revoked.is_some() { "revoked" } else { "ignored" },
                "revoked": revoked.is_some(),
                "key_id": revoked.map(|r| r.key_id),
            }))
            .into_response())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_png(data: &[u8], width: u32, height: u32) {
        assert_eq!(&data[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let image = load(Cursor::new(data), ImageFormat::Png).expect("decode png");
        assert_eq!((image.width(), image.height()), (width, height));
    }

    fn unique_colors(data: &[u8]) -> usize {
        let image = load(Cursor::new(data), ImageFormat::Png)
            .expect("decode png")
            .into_rgba8();
        let mut colors = std::collections::HashSet::new();
        for pixel in image.pixels() {
            colors.insert([pixel[0], pixel[1], pixel[2], pixel[3]]);
        }
        colors.len()
    }

    #[test]
    fn encode_svg_quantizes_png_palette_and_composites_translucent_jpeg() {
        let limits = must_new_render_limits();
        let gradient_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128"><defs><linearGradient id="gx" x1="0%" y1="0%" x2="100%" y2="0%"><stop offset="0%" stop-color="#ff0000"/><stop offset="100%" stop-color="#00ff00"/></linearGradient><linearGradient id="gy" x1="0%" y1="0%" x2="0%" y2="100%"><stop offset="0%" stop-color="#0000ff" stop-opacity="0"/><stop offset="100%" stop-color="#0000ff" stop-opacity="1"/></linearGradient></defs><rect width="128" height="128" fill="url(#gx)"/><rect width="128" height="128" fill="url(#gy)"/></svg>"##;

        let q0 = encode_svg(gradient_svg, FormatType::Png, 0, 1.0, &limits).expect("q0");
        let q40 = encode_svg(gradient_svg, FormatType::Png, 40, 1.0, &limits).expect("q40");
        let q80 = encode_svg(gradient_svg, FormatType::Png, 80, 1.0, &limits).expect("q80");
        let q100 = encode_svg(gradient_svg, FormatType::Png, 100, 1.0, &limits).expect("q100");
        for data in [&q0, &q40, &q80, &q100] {
            assert_png(data, 128, 128);
        }
        let n0 = unique_colors(&q0);
        let n40 = unique_colors(&q40);
        let n100 = unique_colors(&q100);
        assert!(n0 > 256, "gradient SVG should exceed 256 colors, got {n0}");
        assert!(n40 <= 128, "q40 unique colors {n40} > 128");
        assert!(n100 <= 256, "q100 unique colors {n100} > 256");
        assert!(n40 < n100, "expected n40 ({n40}) < n100 ({n100})");
        assert!(q40.len() < q0.len());

        let transparent_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32"><rect x="8" y="8" width="16" height="16" fill="#2563eb"/></svg>"##;
        let jpg = encode_svg(transparent_svg, FormatType::Jpeg, 0, 1.0, &limits).expect("jpeg");
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        let rgb = load(Cursor::new(&jpg), ImageFormat::Jpeg)
            .expect("decode jpeg")
            .into_rgb8();
        let corner = rgb.get_pixel(0, 0);
        assert!(
            corner[0] >= 250 && corner[1] >= 250 && corner[2] >= 250,
            "expected transparent JPEG corner composited onto white, got {corner:?}"
        );
    }

    #[test]
    fn render_chart_png_quality_changes_output() {
        let chart = |quality: Option<&str>| {
            let q = quality
                .map(|value| format!(r#","quality":{value}"#))
                .unwrap_or_default();
            format!(
                r#"{{"type":"bar","width":80,"height":48{q},"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
            )
        };
        let omitted = render_chart(chart(None).as_bytes(), FormatType::Png).expect("default");
        let raw = render_chart(chart(Some("0")).as_bytes(), FormatType::Png).expect("q0");
        let mid = render_chart(chart(Some("80")).as_bytes(), FormatType::Png).expect("q80");
        let high = render_chart(chart(Some("150")).as_bytes(), FormatType::Png).expect("q150");
        let best = render_chart(chart(Some("100")).as_bytes(), FormatType::Png).expect("q100");
        let defaulted = render_chart(
            br#"{"type":"bar","width":80,"height":48,"quality":80.5,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#,
            FormatType::Png,
        )
        .expect("float");
        assert_eq!(omitted, raw);
        assert_eq!(defaulted, raw);
        assert_png(&raw, 80, 48);
        assert_png(&mid, 80, 48);
        assert!(raw.len() > mid.len());
        assert_eq!(high, best);
    }

    #[test]
    fn render_chart_jpeg_quality_changes_output() {
        let chart = |quality: Option<&str>| {
            let q = quality
                .map(|value| format!(r#","quality":{value}"#))
                .unwrap_or_default();
            format!(
                r#"{{"type":"bar","width":80,"height":48{q},"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
            )
        };
        let default_jpg =
            render_chart(chart(None).as_bytes(), FormatType::Jpeg).expect("default jpg");
        let q92 = render_chart(chart(Some("92")).as_bytes(), FormatType::Jpeg).expect("q92");
        let low = render_chart(chart(Some("40")).as_bytes(), FormatType::Jpeg).expect("q40");
        assert_eq!(&default_jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(default_jpg, q92);
        assert!(q92.len() > low.len());

        let jpg_2x = render_chart_with_scale(chart(None).as_bytes(), FormatType::Jpeg, Some(2.0))
            .expect("jpg 2x");
        let decoded = load(Cursor::new(&jpg_2x), ImageFormat::Jpeg).expect("decode jpg 2x");
        assert_eq!((decoded.width(), decoded.height()), (160, 96));
    }

    #[test]
    fn render_chart_scale_produces_hidpi_raster_and_enforces_limits() {
        let with_body_scale = br#"{"type":"bar","width":80,"height":48,"scale":2,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let scaled_2x = render_chart(with_body_scale, FormatType::Png).expect("body scale 2");
        assert_png(&scaled_2x, 160, 96);

        let query_override =
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(3.0)).expect("query 3");
        assert_png(&query_override, 240, 144);

        let fractional =
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(1.5)).expect("1.5x");
        assert_png(&fractional, 120, 72);

        // SVG ignores valid scale factors cleanly.
        let svg_ignored =
            render_chart_with_scale(with_body_scale, FormatType::Svg, Some(3.0)).expect("svg");
        assert!(svg_ignored.starts_with(b"<svg"));

        // Auto-sized Mermaid diagrams scale from intrinsic SVG dimensions.
        let mermaid = br#"{"type":"mermaid","source":"flowchart LR\n  A[Start] --> B[Done]"}"#;
        let mermaid_1x = render_chart_with_scale(mermaid, FormatType::Png, None).expect("m 1x");
        let mermaid_2x =
            render_chart_with_scale(mermaid, FormatType::Png, Some(2.0)).expect("m 2x");
        let img1 = load(Cursor::new(&mermaid_1x), ImageFormat::Png).expect("decode 1x");
        let img2 = load(Cursor::new(&mermaid_2x), ImageFormat::Png).expect("decode 2x");
        assert_eq!(
            (img2.width(), img2.height()),
            (img1.width() * 2, img1.height() * 2)
        );

        // Out-of-range and non-numeric scales are rejected.
        for bad in [
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(0.5)),
            render_chart_with_scale(with_body_scale, FormatType::Png, Some(5.0)),
            render_chart(
                br#"{"type":"bar","scale":"2","x_axis_data":["a"],"series_list":[{"name":"A","data":[1]}]}"#,
                FormatType::Png,
            ),
        ] {
            assert_eq!(bad.unwrap_err().code, "invalid_scale");
        }

        // Scaling beyond max_canvas_side is rejected.
        let near_limit = br#"{"type":"bar","width":5000,"height":400,"x_axis_data":["a"],"series_list":[{"name":"A","data":[1]}]}"#;
        let err = render_chart_with_scale(near_limit, FormatType::Png, Some(2.0)).unwrap_err();
        assert_eq!(err.code, "limit_exceeded");
    }

    #[test]
    fn render_chart_accepts_charts_rs_2_2_options() {
        let samples: &[&[u8]] = &[
            br#"{"type":"radar","width":80,"height":80,"shape":"circle","indicators":[{"name":"A","min":1,"max":10},{"name":"B","max":10},{"name":"C","max":10}],"series_list":[{"name":"S","data":[5,6,7]}]}"#,
            br#"{"type":"scatter","width":120,"height":80,"contour":{},"marginal":{},"series_list":[{"name":"A","data":[1,2,3,4,5,6]}]}"#,
            br#"{"type":"line","width":80,"height":48,"x_axis_data":["a","b","c"],"series_list":[{"name":"A","data":[1,3,2],"mark_points":[{"category":"index","index":1}]}]}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(
                svg.windows(4).any(|w| w == b"<svg"),
                "{}",
                String::from_utf8_lossy(svg.as_ref())
            );
        }
    }

    #[test]
    fn render_chart_supports_mermaid_aliases_and_demo_map() {
        let samples: &[&[u8]] = &[
            br#"{"type":"mermaid","source":"flowchart LR\n  A[Client] --> B[(DB)]"}"#,
            br#"{"type":"multi_chart","child_charts":[{"type":"bar","x_axis_data":["A"],"series_list":[{"name":"S","data":[1]}]}]}"#,
            br#"{"type":"multi","child_charts":[{"type":"pie","series_list":[{"name":"A","data":[10]}]}]}"#,
            br#"{"type":"guage","series_list":[{"name":"CPU","data":[72]}]}"#,
            br#"{"type":"map","geo_json":"demo","data":[["Alder",10],["Birch",20]]}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(svg.starts_with(b"<svg"));
        }
    }

    #[test]
    fn render_chart_supports_charts_rs_2_5_types_and_dot_errors() {
        let samples: &[&[u8]] = &[
            br#"{"type":"stat","items":[{"label":"Orders","value":3204,"delta":12.5,"sparkline":[3,4,5]}]}"#,
            br#"{"type":"timeline","periods":[{"label":"Q1","events":["Beta"]},{"label":"Q2","events":["GA"]}]}"#,
            br#"{"type":"word_cloud","words":[{"name":"Rust","value":95},{"name":"DOT","value":70}]}"#,
            br#"{"type":"dot","source":"digraph { rankdir=LR; Client -> Gateway -> Database; }"}"#,
            br#"{"type":"dot","source":"graph { A -- B; B -- C; }"}"#,
            br#"{"type":"mermaid","source":"gitGraph\n  commit id: \"init\"\n  branch dev\n  commit id: \"feat\""}"#,
            br#"{"type":"mermaid","source":"architecture-beta\n  service gw(gateway)[Gateway]\n  service db(database)[DB]\n  gw:R --> L:db"}"#,
        ];
        for json in samples {
            let svg = render_chart(json, FormatType::Svg).expect("svg");
            assert!(svg.starts_with(b"<svg"));
        }

        let bad_dot = br#"{"type":"dot","source":"digraph { A -> ; }"}"#;
        let err = render_chart(bad_dot, FormatType::Svg).unwrap_err();
        assert_eq!(err.category, "dot");
        assert_eq!(err.code, "dot");
    }

    #[test]
    fn render_chart_enforces_render_limits() {
        let oversized = serde_json::json!({
            "type": "bar",
            "width": 20000,
            "x_axis_data": ["a"],
            "series_list": [{"name": "A", "data": [1]}]
        });
        let err = render_chart(oversized.to_string().as_bytes(), FormatType::Svg).unwrap_err();
        assert!(err.message.contains("max_canvas_side"));
    }

    #[tokio::test]
    async fn short_link_routes_create_fetch_and_render() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(32));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                free_max_ttl: 7200,
                max_entries: 32,
                base_url: "https://charts.example.com".to_string(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/charts/short-links?format=svg&ttl=120")
            .body(Body::from(chart_body))
            .unwrap();
        let create_res = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(id.len(), 10);
        assert_eq!(created["path"], format!("/s/{id}"));
        assert_eq!(created["url"], format!("https://charts.example.com/s/{id}"));
        assert_eq!(created["ttl"], 120);

        // Fetch stored JSON metadata.
        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_bytes = meta_res.into_body().collect().await.unwrap().to_bytes();
        let meta: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
        assert_eq!(meta["options"]["width"], 80);

        // Preview as default SVG.
        let svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(
            svg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let svg_bytes = svg_res.into_body().collect().await.unwrap().to_bytes();
        assert!(svg_bytes.starts_with(b"<svg"));

        // Override preview format & HiDPI scale on the short link.
        let png_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}?format=png&scale=2"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(png_res.status(), StatusCode::OK);
        assert_eq!(
            png_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let png_bytes = png_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&png_bytes, 160, 96);

        // Unknown ID returns 404.
        for path in ["/s/missingId1", "/api/charts/short-links/missingId1"] {
            let not_found = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(not_found.status(), StatusCode::NOT_FOUND);
        }

        // Invalid options or ttl=0 fail pre-validation with 400; oversized Free ttl clamps to free_max_ttl.
        let bad_chart_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png")
                    .body(Body::from(r#"{"type":"bar","theme":"bogus"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_chart_res.status(), StatusCode::BAD_REQUEST);

        let zero_ttl_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?ttl=0")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(zero_ttl_res.status(), StatusCode::BAD_REQUEST);

        let clamped_ttl_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?ttl=999999")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(clamped_ttl_res.status(), StatusCode::OK);
        let clamped_json: serde_json::Value = serde_json::from_slice(
            &clamped_ttl_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(clamped_json["ttl"], 7200);
    }

    #[tokio::test]
    async fn short_link_routes_sql_store_enforces_ttl_and_purge() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkRecord, ShortLinkStore, StoreFuture};
        use axum::http::StatusCode;
        use std::time::Duration;
        use tower::ServiceExt;

        struct SqlMockStore {
            inner: MemoryStore,
        }

        impl ShortLinkStore for SqlMockStore {
            fn backend_name(&self) -> &'static str {
                "postgres"
            }

            fn supports_ttl(&self) -> bool {
                true
            }

            fn insert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                _ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<bool, String>> {
                assert!(record.expires_at.is_some());
                // Retain row without timer eviction to simulate SQL storage + explicit purge_expired.
                self.inner.insert(id, record, None)
            }

            fn upsert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                owner_key_id: &'a str,
                _ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<crate::short_link::UpsertOutcome, String>> {
                assert!(record.expires_at.is_some());
                self.inner.upsert(id, record, owner_key_id, None)
            }

            fn get<'a>(
                &'a self,
                id: &'a str,
            ) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
                Box::pin(async move {
                    let now = Timestamp::now().as_second();
                    let found = self.inner.get(id).await?;
                    Ok(found.filter(|r| r.expires_at.is_none_or(|exp| exp > now)))
                })
            }

            fn purge_expired<'a>(&'a self) -> StoreFuture<'a, Result<u64, String>> {
                self.inner.purge_expired()
            }
        }

        let store = Arc::new(SqlMockStore {
            inner: MemoryStore::new(16),
        });
        let svc = Arc::new(ShortLinkService::new(
            store.clone(),
            ShortLinkConfig {
                store: "postgres".to_string(),
                default_ttl: 3600,
                max_ttl: 7200,
                free_max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc.clone());

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&ttl=999999")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        assert_eq!(created["ttl"], 7200);
        assert!(created["expires_at"].is_i64());

        let id = created["id"].as_str().unwrap();
        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_bytes = meta_res.into_body().collect().await.unwrap().to_bytes();
        let meta: serde_json::Value = serde_json::from_slice(&meta_bytes).unwrap();
        assert_eq!(meta["expires_at"], created["expires_at"]);

        let svg_res = app
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        let cc = svg_res
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cc.starts_with("public, max-age="));

        // Insert a pre-expired record directly to verify SQL-style query filtering and physical purge.
        let expired_rec = crate::short_link::ShortLinkRecord {
            format: "svg".to_string(),
            scale: 1.0,
            options: serde_json::json!({"type": "bar"}),
            created_at: Timestamp::now().as_second() - 120,
            expires_at: Some(Timestamp::now().as_second() - 10),
            ..Default::default()
        };
        store
            .insert("sqlExpired", &expired_rec, None)
            .await
            .unwrap();
        assert!(svc.get("sqlExpired").await.unwrap().is_none());
        assert_eq!(svc.purge_expired().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn short_link_creation_requires_successful_svg_render_and_scale_bounds() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkRecord, ShortLinkStore, StoreFuture};
        use axum::http::StatusCode;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        use tower::ServiceExt;

        struct CountingStore {
            inner: MemoryStore,
            inserts: AtomicUsize,
        }

        impl ShortLinkStore for CountingStore {
            fn get<'a>(
                &'a self,
                id: &'a str,
            ) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
                self.inner.get(id)
            }

            fn insert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<bool, String>> {
                self.inserts.fetch_add(1, Ordering::SeqCst);
                self.inner.insert(id, record, ttl)
            }

            fn upsert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                owner_key_id: &'a str,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<crate::short_link::UpsertOutcome, String>> {
                self.inner.upsert(id, record, owner_key_id, ttl)
            }
        }

        let store = Arc::new(CountingStore {
            inner: MemoryStore::new(16),
            inserts: AtomicUsize::new(0),
        });
        let svc = Arc::new(ShortLinkService::new(
            store.clone(),
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        // 1. Render-failing payloads must return 400 and never persist a short link.
        let bad_mermaid = r#"{"type":"mermaid","source":"not_a_real_diagram\n  a --> b"}"#;
        let bad_mermaid_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .body(Body::from(bad_mermaid))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_mermaid_res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        let missing_map = r#"{"type":"map","geo_json":"nonexistent_map_for_short_link_test","series_list":[{"name":"A","data":[{"name":"X","value":1}]}]}"#;
        let missing_map_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .body(Body::from(missing_map))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_map_res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        // 2. Unscaled width within max_canvas_side, but width * scale > max_canvas_side for PNG -> 400 limit_exceeded.
        let side = (must_new_render_limits().max_canvas_side * 0.6).round() as u32;
        let wide_chart = format!(
            r#"{{"type":"bar","width":{side},"height":200,"x_axis_data":["a","b"],"series_list":[{{"name":"A","data":[1,3]}}]}}"#
        );
        let scaled_png_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png&scale=2")
                    .body(Body::from(wide_chart.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(scaled_png_res.status(), StatusCode::BAD_REQUEST);
        let err_bytes = scaled_png_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let err_json: serde_json::Value = serde_json::from_slice(&err_bytes).unwrap();
        assert_eq!(err_json["code"], "limit_exceeded");
        assert_eq!(store.inserts.load(Ordering::SeqCst), 0);

        // 3. Same wide payload requested as SVG succeeds (scale does not affect vector SVG bounds).
        let svg_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&scale=2")
                    .body(Body::from(wide_chart))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(store.inserts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn static_favicon_and_index_assets_are_served() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let index_res = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(index_res.status(), StatusCode::OK);
        let index_ct = index_res
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(index_ct.contains("text/html"));
        let index_bytes = index_res.into_body().collect().await.unwrap().to_bytes();
        let index_html = String::from_utf8_lossy(&index_bytes);
        assert!(index_html.contains("favicon.svg"));
        assert!(index_html.contains("favicon.ico"));
        assert!(index_html.contains("apple-touch-icon.png"));

        let svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/favicon.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        assert_eq!(
            svg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let svg_bytes = svg_res.into_body().collect().await.unwrap().to_bytes();
        assert!(svg_bytes.starts_with(b"<svg"));

        let ico_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/favicon.ico")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ico_res.status(), StatusCode::OK);
        let ico_ct = ico_res
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(
            ico_ct.contains("icon"),
            "unexpected favicon.ico Content-Type: {ico_ct}"
        );
        let ico_bytes = ico_res.into_body().collect().await.unwrap().to_bytes();
        assert!(ico_bytes.starts_with(&[0, 0, 1, 0]));

        let touch_res = app
            .oneshot(
                Request::builder()
                    .uri("/apple-touch-icon.png")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(touch_res.status(), StatusCode::OK);
        assert_eq!(
            touch_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let touch_bytes = touch_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&touch_bytes, 180, 180);
    }

    #[tokio::test]
    async fn short_link_extension_overrides_format_and_falls_back_when_unknown() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        let chart_body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png&scale=2")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(create_res.status(), StatusCode::OK);
        let create_bytes = create_res.into_body().collect().await.unwrap().to_bytes();
        let created: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
        let id = created["id"].as_str().unwrap().to_string();

        // Stored format (png at 2x = 160x96).
        let default_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(default_res.status(), StatusCode::OK);
        assert_eq!(
            default_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_PNG.as_ref()
        );
        let default_bytes = default_res.into_body().collect().await.unwrap().to_bytes();
        assert_png(&default_bytes, 160, 96);

        // .svg and .SVG suffixes override stored png format.
        for path in [format!("/s/{id}.svg"), format!("/s/{id}.SVG")] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                res.headers().get(header::CONTENT_TYPE).unwrap(),
                mime::IMAGE_SVG.as_ref()
            );
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.starts_with(b"<svg"));
        }

        // .jpg and .webp suffixes override stored png format.
        let jpg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.jpg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(jpg_res.status(), StatusCode::OK);
        assert_eq!(
            jpg_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_JPEG.as_ref()
        );
        let jpg_bytes = jpg_res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&jpg_bytes[..2], &[0xFF, 0xD8]);

        let webp_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.webp"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(webp_res.status(), StatusCode::OK);
        assert_eq!(
            webp_res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/webp"
        );

        // Unrecognized or empty suffixes fall back to the stored format (png 2x).
        for path in [
            format!("/s/{id}.unknown"),
            format!("/s/{id}.tar.gz"),
            format!("/s/{id}."),
        ] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(&path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(
                res.headers().get(header::CONTENT_TYPE).unwrap(),
                mime::IMAGE_PNG.as_ref()
            );
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            assert_png(&bytes, 160, 96);
        }

        // Explicit ?format= query parameter wins over extension suffix.
        let query_wins = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}.svg?format=jpeg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query_wins.status(), StatusCode::OK);
        assert_eq!(
            query_wins.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::IMAGE_JPEG.as_ref()
        );

        // Missing or empty IDs with suffix return 404.
        for path in ["/s/missingId1.svg", "/s/.svg"] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::NOT_FOUND);
        }

        // Metadata endpoint also parses optional extension suffixes cleanly.
        let meta_svg = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}.svg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_svg.status(), StatusCode::OK);
        let meta_svg_json: serde_json::Value =
            serde_json::from_slice(&meta_svg.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(meta_svg_json["id"], id);
        assert_eq!(meta_svg_json["format"], "svg");

        let meta_unknown = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}.unknown"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_unknown.status(), StatusCode::OK);
        let meta_unknown_json: serde_json::Value =
            serde_json::from_slice(&meta_unknown.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(meta_unknown_json["format"], "png");
    }

    #[tokio::test]
    async fn render_chart_and_sources_support_charts_rs_2_6_diagrams_and_transpilers() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use axum::http::StatusCode;
        use tower::ServiceExt;

        // 1. All six new 2.6 diagram languages render through render_chart_with_scale + aliases normalize cleanly.
        for (raw_type, normalized, payload) in [
            (
                "dbml",
                "dbml",
                r#"{"type":"dbml","source":"Table users { id int [pk] }\nTable orders { id int [pk]\n user_id int [ref: > users.id] }"}"#,
            ),
            (
                "wavedrom",
                "wavedrom",
                r#"{"type":"wavedrom","source":"{ signal: [{ name: 'clk', wave: 'p...' }, { name: 'req', wave: '01.0' }] }"}"#,
            ),
            (
                "svgbob",
                "svgbob",
                r#"{"type":"svgbob","source":"+---+     +---+\n| A | --> | B |\n+---+     +---+"}"#,
            ),
            (
                "puml",
                "plantuml",
                r#"{"type":"puml","source":"@startuml\nAlice -> Bob : Hi\n@enduml"}"#,
            ),
            (
                "structurizr",
                "c4",
                r#"{"type":"structurizr","source":"workspace {\n  model {\n    u = person \"User\"\n    s = softwareSystem \"App\"\n    u -> s \"Uses\"\n  }\n  views {\n    systemContext s {\n      include *\n      autoLayout lr\n    }\n  }\n}"}"#,
            ),
            (
                "d2",
                "d2",
                r#"{"type":"d2","source":"web -> api: HTTPS\napi -> db: SQL"}"#,
            ),
        ] {
            assert_eq!(normalize_chart_type(raw_type), normalized);
            let svg = render_chart(payload.as_bytes(), FormatType::Svg)
                .unwrap_or_else(|err| panic!("failed rendering {raw_type}: {}", err.message));
            assert!(svg.starts_with(b"<svg"));
        }

        // 2. Diagram errors preserve language-specific category in HttpError.
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let bad_dbml = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(r#"{"type":"dbml","source":"Table broken {"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_dbml.status(), StatusCode::BAD_REQUEST);
        let bad_dbml_json: serde_json::Value =
            serde_json::from_slice(&bad_dbml.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(bad_dbml_json["category"], "dbml");

        // 3. GET /api/sources/formats returns all 10 source formats.
        let fmts_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/sources/formats")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fmts_res.status(), StatusCode::OK);
        let fmts_json: serde_json::Value =
            serde_json::from_slice(&fmts_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(fmts_json.as_array().unwrap().len(), 10);

        // 4. POST /api/sources/convert with JSON wrapper { format, input }.
        let convert_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "format": "sql_ddl",
                            "input": "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(convert_res.status(), StatusCode::OK);
        let convert_json: serde_json::Value =
            serde_json::from_slice(&convert_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(convert_json["format"], "sql_ddl");
        assert_eq!(convert_json["language"], "mermaid");
        assert!(
            convert_json["source"]
                .as_str()
                .unwrap()
                .contains("erDiagram")
        );

        // 5. POST /api/sources/convert?format=json&render=svg accepts raw JSON directly as input.
        let render_source_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert?format=json&render=svg")
                    .body(Body::from(r#"{"service":"billing","ports":[8080,8443]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(render_source_res.status(), StatusCode::OK);
        assert_eq!(
            render_source_res
                .headers()
                .get(header::CONTENT_TYPE)
                .unwrap(),
            mime::IMAGE_SVG.as_ref()
        );
        let rendered_svg = render_source_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(rendered_svg.starts_with(b"<svg"));
    }

    #[tokio::test]
    async fn example_thumbs_endpoint_renders_all_and_handles_etag_and_invalid_theme() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/examples/thumbs?theme=ant")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let etag = res.headers().get(header::ETAG).unwrap().clone();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let thumbs: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&body).unwrap();
        let expected_count = examples::all_examples().count();
        assert_eq!(thumbs.len(), expected_count);
        for item in examples::all_examples() {
            let svg = thumbs
                .get(&item.id)
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("missing thumb for {}", item.id));
            assert!(svg.starts_with("<svg"), "thumb {} is not svg", item.id);
        }

        // Subsequent request with If-None-Match returns 304 Not Modified.
        let res_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/examples/thumbs?theme=ant")
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_304.status(), StatusCode::NOT_MODIFIED);

        // Unknown theme returns 400 invalid_theme.
        let bad_theme = app
            .oneshot(
                Request::builder()
                    .uri("/api/examples/thumbs?theme=nonexistent_theme_xyz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_theme.status(), StatusCode::BAD_REQUEST);
        let err_json: serde_json::Value =
            serde_json::from_slice(&bad_theme.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(err_json["code"], "invalid_theme");
    }

    #[tokio::test]
    async fn cached_endpoints_support_br_gzip_and_etag_304() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        for uri in ["/", "/favicon.svg", "/llms-full.txt", "/api/examples"] {
            let br_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::ACCEPT_ENCODING, "br")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(br_res.status(), StatusCode::OK, "br {uri}");
            assert_eq!(
                br_res.headers().get(header::CONTENT_ENCODING).unwrap(),
                "br",
                "br encoding missing for {uri}"
            );
            let etag = br_res.headers().get(header::ETAG).unwrap().clone();

            let gz_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::ACCEPT_ENCODING, "gzip")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(gz_res.status(), StatusCode::OK, "gzip {uri}");
            assert_eq!(
                gz_res.headers().get(header::CONTENT_ENCODING).unwrap(),
                "gzip",
                "gzip encoding missing for {uri}"
            );

            let res_304 = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::IF_NONE_MATCH, etag)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res_304.status(), StatusCode::NOT_MODIFIED, "304 {uri}");
        }
    }

    #[tokio::test]
    async fn short_link_cache_respects_etag_and_ttl_expiry() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        let body = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let created_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&ttl=1")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created_res.status(), StatusCode::OK);
        let created_json: serde_json::Value =
            serde_json::from_slice(&created_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let id = created_json["id"].as_str().unwrap().to_string();

        let hit1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(hit1.status(), StatusCode::OK);
        assert_eq!(
            hit1.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=1"
        );
        let etag = hit1.headers().get(header::ETAG).unwrap().clone();
        let bytes1 = hit1.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes1.starts_with(b"<svg"));

        let hit_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(hit_304.status(), StatusCode::NOT_MODIFIED);

        tokio::time::sleep(std::time::Duration::from_millis(1150)).await;
        let expired = app
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(expired.status(), StatusCode::NOT_FOUND);
    }

    fn avif_ispe_dimensions(avif: &[u8]) -> Option<(u32, u32)> {
        let pos = avif.windows(4).position(|w| w == b"ispe")?;
        let dims = avif.get(pos + 8..pos + 16)?;
        let w = u32::from_be_bytes([dims[0], dims[1], dims[2], dims[3]]);
        let h = u32::from_be_bytes([dims[4], dims[5], dims[6], dims[7]]);
        Some((w, h))
    }

    #[tokio::test]
    async fn get_preview_sets_cache_control_and_handles_etag_304() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(8));
        let svc = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_short_links(svc);

        let opts = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[1,3]}]}"#;
        let uri = format!("/api/charts?opts={}&format=svg", urlencoding::encode(opts));

        let res = app
            .clone()
            .oneshot(Request::builder().uri(&uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=3600, s-maxage=86400"
        );
        let etag = res.headers().get(header::ETAG).unwrap().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes.starts_with(b"<svg"));

        let res_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&uri)
                    .header(header::IF_NONE_MATCH, etag.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res_304.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(res_304.headers().get(header::ETAG).unwrap(), &etag);
        assert_eq!(
            res_304.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=3600, s-maxage=86400"
        );

        let bad_scale_uri = format!(
            "/api/charts?opts={}&format=png&scale=5",
            urlencoding::encode(opts)
        );
        let bad_res = app
            .oneshot(
                Request::builder()
                    .uri(&bad_scale_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn direct_resvg_avif_webp_determinism() {
        let payload = br#"{"type":"bar","width":96,"height":64,"x_axis_data":["a","b"],"series_list":[{"name":"A","data":[2,5]}]}"#;

        let avif_1x =
            render_chart_with_scale(payload, FormatType::Avif, None).expect("avif 1x render");
        assert_eq!(&avif_1x[4..12], b"ftypavif");
        assert_eq!(avif_ispe_dimensions(&avif_1x), Some((96, 64)));

        let avif_2x =
            render_chart_with_scale(payload, FormatType::Avif, Some(2.0)).expect("avif 2x render");
        assert_eq!(&avif_2x[4..12], b"ftypavif");
        assert_eq!(avif_ispe_dimensions(&avif_2x), Some((192, 128)));

        let webp_2x =
            render_chart_with_scale(payload, FormatType::Webp, Some(2.0)).expect("webp 2x render");
        let img_webp = load(Cursor::new(&webp_2x), ImageFormat::WebP).expect("decode webp 2x");
        assert_eq!((img_webp.width(), img_webp.height()), (192, 128));

        // Repeated identical calls produce identical output bytes.
        let svg_a = render_chart_with_scale(payload, FormatType::Svg, None).expect("svg a");
        let svg_b = render_chart_with_scale(payload, FormatType::Svg, Some(2.0)).expect("svg b");
        assert_eq!(svg_a, svg_b);
        assert_eq!(
            avif_2x,
            render_chart_with_scale(payload, FormatType::Avif, Some(2.0)).unwrap()
        );
    }

    #[tokio::test]
    async fn render_charts_endpoints_and_short_links_support_source_formats() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        let go_mod_source = "example.com/app github.com/gin-gonic/gin@v1.10.0\ngithub.com/gin-gonic/gin@v1.10.0 golang.org/x/net@v0.34.0";

        // 1. Direct `type: "go_mod_graph"` and alias `type: "gomod"` render on /api/charts/svg & /api/charts/png.
        for ty in ["go_mod_graph", "gomod"] {
            assert_eq!(normalize_chart_type(ty), "go_mod_graph");
            let payload = serde_json::json!({
                "type": ty,
                "title_text": "Go Modules",
                "source": go_mod_source
            })
            .to_string();

            let svg_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/svg")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(payload.clone()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(svg_res.status(), StatusCode::OK, "svg status for {ty}");
            let svg_bytes = svg_res.into_body().collect().await.unwrap().to_bytes();
            assert!(svg_bytes.starts_with(b"<svg"));

            let png_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/png?scale=2")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(payload))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(png_res.status(), StatusCode::OK, "png status for {ty}");
            let png_bytes = png_res.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(&png_bytes[..4], b"\x89PNG");
        }

        // 2. GET /api/charts?opts=... works for go_mod_graph.
        let get_opts = serde_json::json!({
            "type": "go_mod_graph",
            "source": go_mod_source
        })
        .to_string();
        let get_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/charts?opts={}&format=svg",
                        urlencoding::encode(&get_opts)
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_res.status(), StatusCode::OK);
        let get_bytes = get_res.into_body().collect().await.unwrap().to_bytes();
        assert!(get_bytes.starts_with(b"<svg"));

        // 3. Wrapper `{ "type": "source", "format": "go_mod_graph", "input": "..." }` works.
        let wrapper_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "type": "source",
                            "format": "go_mod_graph",
                            "input": go_mod_source
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wrapper_res.status(), StatusCode::OK);
        assert!(
            wrapper_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"<svg")
        );

        // 4. Embedded JSON value in `"source"` for `"type": "json"` works.
        let json_obj_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "type": "json",
                            "source": {"service": "billing", "ports": [8080, 8443]}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(json_obj_res.status(), StatusCode::OK);
        assert!(
            json_obj_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"<svg")
        );

        // 5. Short-link round-trip preserves original source options and renders via /s/{id}.
        let link_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(get_opts))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(link_res.status(), StatusCode::OK);
        let link_json: serde_json::Value =
            serde_json::from_slice(&link_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let id = link_json["id"].as_str().unwrap();

        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_json: serde_json::Value =
            serde_json::from_slice(&meta_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(meta_json["options"]["type"], "go_mod_graph");

        let rendered_link = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rendered_link.status(), StatusCode::OK);
        assert!(
            rendered_link
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"<svg")
        );

        // 6. Error cases: missing source/input and invalid/missing format for `type: "source"`.
        let missing_src = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(r#"{"type":"go_mod_graph"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_src.status(), StatusCode::BAD_REQUEST);
        let missing_src_json: serde_json::Value =
            serde_json::from_slice(&missing_src.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(missing_src_json["code"], "missing_source");

        for bad_source_payload in [
            r#"{"type":"source","source":"a b"}"#,
            r#"{"type":"source","format":"unknown_fmt","source":"a b"}"#,
        ] {
            let bad_fmt = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/svg")
                        .body(Body::from(bad_source_payload))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_fmt.status(), StatusCode::BAD_REQUEST);
            let bad_fmt_json: serde_json::Value =
                serde_json::from_slice(&bad_fmt.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(bad_fmt_json["code"], "invalid_source_format");
        }
    }

    fn pdf_media_box(pdf: &[u8]) -> Option<(f32, f32)> {
        let pos = pdf.windows(9).position(|w| w == b"/MediaBox")?;
        let rest = std::str::from_utf8(pdf.get(pos + 9..)?).ok()?;
        let start = rest.find('[')?;
        let end = rest[start + 1..].find(']')?;
        let nums: Vec<f32> = rest[start + 1..start + 1 + end]
            .split_whitespace()
            .filter_map(|s| s.parse::<f32>().ok())
            .collect();
        if nums.len() == 4 {
            Some((nums[2] - nums[0], nums[3] - nums[1]))
        } else {
            None
        }
    }

    #[tokio::test]
    async fn render_chart_supports_pdf_endpoints_sources_short_links_and_limits() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 16,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let app = new_router_with_short_links(svc);

        let bar_payload = r#"{"type":"bar","width":200,"height":120,"x_axis_data":["Mon","Tue"],"series_list":[{"name":"Visits","data":[10,20]}]}"#;

        // 1. POST /api/charts/pdf (1x and 2x scale)
        let pdf_1x_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/pdf")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bar_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pdf_1x_res.status(), StatusCode::OK);
        assert_eq!(
            pdf_1x_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        let pdf_1x = pdf_1x_res.into_body().collect().await.unwrap().to_bytes();
        assert!(pdf_1x.starts_with(b"%PDF-"));

        let pdf_2x_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/pdf?scale=2")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bar_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pdf_2x_res.status(), StatusCode::OK);
        assert_eq!(
            pdf_2x_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        let pdf_2x = pdf_2x_res.into_body().collect().await.unwrap().to_bytes();
        assert!(pdf_2x.starts_with(b"%PDF-"));
        if let (Some((w1, h1)), Some((w2, h2))) = (pdf_media_box(&pdf_1x), pdf_media_box(&pdf_2x)) {
            assert!((w2 - w1 * 2.0).abs() < 0.5, "w1={w1}, w2={w2}");
            assert!((h2 - h1 * 2.0).abs() < 0.5, "h1={h1}, h2={h2}");
        }

        // 2. Scaled page size exceeding max_canvas_side returns 400 limit_exceeded
        let huge_payload = r#"{"type":"bar","width":5000,"height":120,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[1,2]}]}"#;
        let huge_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/pdf?scale=2")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(huge_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(huge_res.status(), StatusCode::BAD_REQUEST);
        let huge_json: serde_json::Value =
            serde_json::from_slice(&huge_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(huge_json["code"], "limit_exceeded");

        // 3. GET /api/charts?format=pdf&opts=... and ETag 304
        let preview_uri = format!(
            "/api/charts?format=pdf&opts={}",
            urlencoding::encode(bar_payload)
        );
        let preview_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&preview_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preview_res.status(), StatusCode::OK);
        assert_eq!(
            preview_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        let etag = preview_res.headers().get(header::ETAG).unwrap().clone();
        let preview_bytes = preview_res.into_body().collect().await.unwrap().to_bytes();
        assert!(preview_bytes.starts_with(b"%PDF-"));

        let preview_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&preview_uri)
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preview_304.status(), StatusCode::NOT_MODIFIED);

        // 4. POST /api/sources/convert?format=sql_ddl&render=pdf
        let conv_pdf_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert?format=sql_ddl&render=pdf")
                    .body(Body::from(
                        "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT PRIMARY KEY, user_id INT REFERENCES users(id));",
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conv_pdf_res.status(), StatusCode::OK);
        assert_eq!(
            conv_pdf_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        let conv_pdf_bytes = conv_pdf_res.into_body().collect().await.unwrap().to_bytes();
        assert!(conv_pdf_bytes.starts_with(b"%PDF-"));

        // 5. Short-link creation with format=pdf and .pdf extension override
        let link_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=pdf")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bar_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(link_res.status(), StatusCode::OK);
        let link_json: serde_json::Value =
            serde_json::from_slice(&link_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(link_json["format"], "pdf");
        let id = link_json["id"].as_str().unwrap();

        let stored_pdf = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stored_pdf.status(), StatusCode::OK);
        assert_eq!(
            stored_pdf.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        assert!(
            stored_pdf
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"%PDF-")
        );

        let svg_link = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bar_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        let svg_link_json: serde_json::Value =
            serde_json::from_slice(&svg_link.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let svg_id = svg_link_json["id"].as_str().unwrap();
        let override_pdf = app
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{svg_id}.pdf"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(override_pdf.status(), StatusCode::OK);
        assert_eq!(
            override_pdf.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        assert!(
            override_pdf
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"%PDF-")
        );
    }

    #[tokio::test]
    async fn ingress_normalization_http_render_short_links_sources_and_strict_validate() {
        use crate::config::{ChartsConfig, ShortLinkConfig};
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(32));
        let svc = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: String::new(),
                default_ttl: 3600,
                max_ttl: 7200,
                max_entries: 32,
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let norm_env = NormalizeEnv::Fixed {
            config: ChartsConfig {
                default_cjk_font: String::new(),
                default_repair: true,
            },
            loaded_fonts: vec![
                "Roboto".to_string(),
                "Noto Sans SC".to_string(),
                "Source Han Sans SC".to_string(),
            ],
        };
        let app = new_router_with_short_links_and_env(svc, norm_env);

        // 1. Mermaid wrapped in ```mermaid ... ``` fences: 200 by default with X-Charts-Applied-Fixes, 400 with ?repair=false
        let fenced_mermaid = serde_json::json!({
            "type": "mermaid",
            "source": "```mermaid\nflowchart LR\n  A[Start] --> B[End]\n```"
        })
        .to_string();

        let repaired_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(fenced_mermaid.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(repaired_res.status(), StatusCode::OK);
        assert_eq!(
            repaired_res
                .headers()
                .get("X-Charts-Applied-Fixes")
                .unwrap(),
            "1"
        );
        assert!(repaired_res.headers().get("X-Charts-Auto-Font").is_none());
        let repaired_svg = repaired_res.into_body().collect().await.unwrap().to_bytes();
        assert!(repaired_svg.starts_with(b"<svg"));

        let strict_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg?repair=false")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(fenced_mermaid.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(strict_res.status(), StatusCode::BAD_REQUEST);

        // GET /api/charts respects ?repair=true|false and includes repair in ETag
        let get_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/charts?format=svg&opts={}",
                        urlencoding::encode(&fenced_mermaid)
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_ok.status(), StatusCode::OK);
        assert_eq!(get_ok.headers().get("X-Charts-Applied-Fixes").unwrap(), "1");
        let etag_repaired = get_ok.headers().get(header::ETAG).unwrap().clone();

        let get_no_repair = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/charts?format=svg&repair=false&opts={}",
                        urlencoding::encode(&fenced_mermaid)
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_no_repair.status(), StatusCode::BAD_REQUEST);

        // For a valid chart, ?repair=true and ?repair=false produce distinct ETags
        let valid_bar = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a"],"series_list":[{"name":"S","data":[1]}]}"#;
        let etag_true = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/charts?format=svg&repair=true&opts={}",
                        urlencoding::encode(valid_bar)
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(header::ETAG)
            .unwrap()
            .clone();
        let etag_false = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/charts?format=svg&repair=false&opts={}",
                        urlencoding::encode(valid_bar)
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .headers()
            .get(header::ETAG)
            .unwrap()
            .clone();
        assert_ne!(etag_true, etag_false);
        assert_ne!(etag_repaired, etag_true);

        // 2. JSON numeric string "120" + "theme": "Dark" repair + CJK auto-font on root
        let cjk_repairable = serde_json::json!({
            "type": "bar",
            "width": "120",
            "theme": "Dark",
            "title_text": "月度访问量",
            "x_axis_data": ["周一", "周二"],
            "series_list": [{"name": "访问", "data": ["120", "240"]}]
        })
        .to_string();

        let bar_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(cjk_repairable.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bar_res.status(), StatusCode::OK);
        assert_eq!(
            bar_res.headers().get("X-Charts-Applied-Fixes").unwrap(),
            "4"
        );
        assert_eq!(
            bar_res.headers().get("X-Charts-Auto-Font").unwrap(),
            "Noto Sans SC"
        );
        let bar_svg = String::from_utf8(
            bar_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(bar_svg.contains("width=\"120\""));
        assert!(bar_svg.contains("Noto Sans SC"));

        // ?repair=false rejects numeric string / capitalized theme
        let bar_no_repair = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg?repair=false")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(cjk_repairable.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bar_no_repair.status(), StatusCode::BAD_REQUEST);

        // 3. multi.child_charts CJK auto-font injection + short-link persistence
        let multi_payload = serde_json::json!({
            "type": "multi_chart",
            "child_charts": [
                {
                    "type": "Bar",
                    "width": "180",
                    "title_text": "中文子图",
                    "x_axis_data": ["甲"],
                    "series_list": [{"name": "S", "data": ["120"]}]
                },
                {
                    "type": "line",
                    "title_text": "English Child",
                    "x_axis_data": ["A"],
                    "series_list": [{"name": "L", "data": [10]}]
                }
            ]
        })
        .to_string();

        let multi_render = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(multi_payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(multi_render.status(), StatusCode::OK);
        assert!(
            multi_render
                .headers()
                .get("X-Charts-Applied-Fixes")
                .is_some()
        );
        assert_eq!(
            multi_render.headers().get("X-Charts-Auto-Font").unwrap(),
            "Noto Sans SC"
        );
        let multi_svg = String::from_utf8(
            multi_render
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(multi_svg.contains("Noto Sans SC"));

        let short_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(multi_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(short_res.status(), StatusCode::OK);
        let short_json: serde_json::Value =
            serde_json::from_slice(&short_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(short_json["applied_fixes"].as_u64().unwrap() >= 3);
        assert_eq!(short_json["auto_font"], "Noto Sans SC");
        let short_id = short_json["id"].as_str().unwrap();

        let meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{short_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_res.status(), StatusCode::OK);
        let meta_json: serde_json::Value =
            serde_json::from_slice(&meta_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(meta_json["options"].get("font_family").is_none());
        assert_eq!(meta_json["options"]["child_charts"][0]["type"], "bar");
        assert_eq!(meta_json["options"]["child_charts"][0]["width"], 180);
        assert_eq!(
            meta_json["options"]["child_charts"][0]["font_family"],
            "Noto Sans SC"
        );
        assert!(
            meta_json["options"]["child_charts"][1]
                .get("font_family")
                .is_none()
        );

        // Short-link creation rejects un-repaired input when ?repair=false
        let short_no_repair = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&repair=false")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(cjk_repairable.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(short_no_repair.status(), StatusCode::BAD_REQUEST);

        // 4. POST /api/sources/convert?render=svg applies theme repair + CJK auto-font
        let conv_render = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert?format=sql_ddl&render=svg&theme=Dark&title_text=%E6%95%B0%E6%8D%AE%E5%BA%93")
                    .body(Body::from("CREATE TABLE users (id INT PRIMARY KEY);"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(conv_render.status(), StatusCode::OK);
        assert_eq!(
            conv_render.headers().get("X-Charts-Applied-Fixes").unwrap(),
            "1"
        );
        assert_eq!(
            conv_render.headers().get("X-Charts-Auto-Font").unwrap(),
            "Noto Sans SC"
        );

        // 5. Strict POST /api/charts/validate does not repair or inject fonts
        let validate_fenced = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/validate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(fenced_mermaid))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(validate_fenced.status(), StatusCode::OK);
        let vf_json: serde_json::Value = serde_json::from_slice(
            &validate_fenced
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(vf_json["valid"], false);
        assert!(!vf_json["issues"].as_array().unwrap().is_empty());

        let validate_cjk_repairable = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/validate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(cjk_repairable))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(validate_cjk_repairable.status(), StatusCode::OK);
        let vc_json: serde_json::Value = serde_json::from_slice(
            &validate_cjk_repairable
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(vc_json["valid"], false);
        assert!(vc_json["issues"].as_array().unwrap().len() >= 3);
        assert!(
            vc_json["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|w| w.as_str().unwrap_or_default().contains("CJK"))
        );

        let validate_valid = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/validate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(validate_valid.status(), StatusCode::OK);
        let vv_json: serde_json::Value = serde_json::from_slice(
            &validate_valid
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(vv_json["valid"], true);
        assert!(vv_json["issues"].as_array().unwrap().is_empty());
        assert!(vv_json["warnings"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn pro_key_auth_admin_webhook_rate_limit_and_payload_limits() {
        use crate::config::{ProKeyConfig, ShortLinkConfig};
        use crate::pro_key::{ProKeyRecord, ProKeyStore, format_pro_key, hmac_sha256};
        use crate::short_link::MemoryStore;
        use tower::ServiceExt;

        let valid_bar = r#"{"type":"bar","width":80,"height":48,"x_axis_data":["a","b"],"series_list":[{"name":"S","data":[1,3]}]}"#;

        // 1. Unconfigured admin/webhook endpoints return 404.
        let unconfigured_svc = Arc::new(ShortLinkService::new(
            Arc::new(MemoryStore::new(16)),
            ShortLinkConfig::default(),
        ));
        let unconfigured_pro = Arc::new(ProKeyService::new_memory(ProKeyConfig::default()));
        let unconfigured_app = new_router_with_services(unconfigured_svc, unconfigured_pro);

        let admin_404 = unconfigured_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .body(Body::from(r#"{"action":"issue","days":30}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_404.status(), StatusCode::NOT_FOUND);

        let webhook_404 = unconfigured_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/webhooks/sponsor")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(webhook_404.status(), StatusCode::NOT_FOUND);

        // 2. Configured admin & webhook + static keys + rate limit (freeRpm=2, proRpm=4)
        let pro_cfg = ProKeyConfig {
            master_secret: "http-master-secret".to_string(),
            static_keys: vec!["static-dev-key".to_string()],
            admin_token: "adm_secret_token".to_string(),
            webhook_secret: "wh_secret_token".to_string(),
            free_rpm: 2,
            pro_rpm: 4,
            pro_max_json_bytes: 4_194_304,
        };
        let store: Arc<dyn ProKeyStore> = Arc::new(crate::pro_key::MemoryProKeyStore::new());
        let pro_keys = Arc::new(ProKeyService::new(store.clone(), pro_cfg));
        let short_links = Arc::new(ShortLinkService::new(
            Arc::new(MemoryStore::new(16)),
            ShortLinkConfig::default(),
        ));
        let app = new_router_with_services(short_links, pro_keys.clone());

        // Admin auth checks (missing -> 401, wrong -> 403)
        let admin_401 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .body(Body::from(r#"{"action":"issue","days":30}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_401.status(), StatusCode::UNAUTHORIZED);

        let admin_403 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .header(header::AUTHORIZATION, "Bearer wrong-token")
                    .body(Body::from(r#"{"action":"issue","days":30}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_403.status(), StatusCode::FORBIDDEN);

        // Admin issue -> extend -> inspect -> render via Bearer, X-Pro-Key, ?key= -> revoke -> 401
        let issue_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .header(header::AUTHORIZATION, "Bearer adm_secret_token")
                    .body(Body::from(
                        r#"{"action":"issue","key_id":"http_pro_1","label":"HTTP User","days":30}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(issue_res.status(), StatusCode::OK);
        let issued_json: serde_json::Value =
            serde_json::from_slice(&issue_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let pro_key = issued_json["pro_key"].as_str().unwrap().to_string();
        let exp1 = issued_json["expires_at"].as_i64().unwrap();

        let extend_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .header(header::AUTHORIZATION, "Bearer adm_secret_token")
                    .body(Body::from(
                        r#"{"action":"extend","key_id":"http_pro_1","days":30}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(extend_res.status(), StatusCode::OK);
        let extended_json: serde_json::Value =
            serde_json::from_slice(&extend_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(extended_json["expires_at"].as_i64().unwrap() > exp1);

        let inspect_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .header(header::AUTHORIZATION, "Bearer adm_secret_token")
                    .body(Body::from(
                        serde_json::json!({"action":"inspect","pro_key":pro_key}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(inspect_res.status(), StatusCode::OK);
        let inspected: serde_json::Value =
            serde_json::from_slice(&inspect_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(inspected["valid"], true);

        // Auth extraction via Bearer, X-Pro-Key, ?key=, and 4th request still allowed (proRpm=4), 5th -> 429
        for (idx, req) in [
            Request::builder()
                .method("POST")
                .uri("/api/charts/svg")
                .header(header::AUTHORIZATION, format!("Bearer {pro_key}"))
                .body(Body::from(valid_bar))
                .unwrap(),
            Request::builder()
                .method("POST")
                .uri("/api/charts/svg")
                .header("X-Pro-Key", pro_key.as_str())
                .body(Body::from(valid_bar))
                .unwrap(),
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/charts/svg?key={}",
                    urlencoding::encode(&pro_key)
                ))
                .body(Body::from(valid_bar))
                .unwrap(),
            Request::builder()
                .method("POST")
                .uri("/api/charts/svg")
                .header("X-Pro-Key", pro_key.as_str())
                .body(Body::from(valid_bar))
                .unwrap(),
        ]
        .into_iter()
        .enumerate()
        {
            let r = app.clone().oneshot(req).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "pro request {idx}");
        }

        let pro_429 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_429.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(pro_429.headers().get(header::RETRY_AFTER).is_some());
        let pro_429_json: serde_json::Value =
            serde_json::from_slice(&pro_429.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(pro_429_json["code"], "rate_limited");

        // Free tier rate limit per IP (freeRpm=2): 2 allowed, 3rd -> 429; different IP allowed
        for _ in 0..2 {
            let r = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/svg")
                        .header("X-Forwarded-For", "198.51.100.1")
                        .body(Body::from(valid_bar))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
        }
        let free_429 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Forwarded-For", "198.51.100.1")
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_429.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(free_429.headers().get(header::RETRY_AFTER).is_some());

        let other_ip_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Forwarded-For", "198.51.100.2")
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(other_ip_ok.status(), StatusCode::OK);

        // Static key succeeds, invalid key -> 401 invalid_pro_key, expired key -> 401 expired_pro_key
        let static_ok = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", "static-dev-key")
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(static_ok.status(), StatusCode::OK);

        let bad_key_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", "ck_pro_fake_0000000000000000")
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_key_res.status(), StatusCode::UNAUTHORIZED);
        let bad_key_json: serde_json::Value =
            serde_json::from_slice(&bad_key_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(bad_key_json["code"], "invalid_pro_key");

        store
            .insert(&ProKeyRecord {
                key_id: "exp_http".to_string(),
                expires_at: Timestamp::now().as_second() - 30,
                label: "expired".to_string(),
                revoked: false,
                created_at: Timestamp::now().as_second() - 60,
            })
            .await
            .unwrap();
        let exp_key = format_pro_key("http-master-secret", "exp_http");
        let exp_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", exp_key)
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exp_res.status(), StatusCode::UNAUTHORIZED);
        let exp_json: serde_json::Value =
            serde_json::from_slice(&exp_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(exp_json["code"], "expired_pro_key");

        // Revoke key via admin -> static/new key still works while revoked key returns 401
        let revoke_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/admin/pro-keys")
                    .header(header::AUTHORIZATION, "Bearer adm_secret_token")
                    .body(Body::from(r#"{"action":"revoke","key_id":"http_pro_1"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoke_res.status(), StatusCode::OK);
        let revoked_auth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked_auth.status(), StatusCode::UNAUTHORIZED);

        // 3. Sponsor webhook: 401 on bad sig, LemonSqueezy issue -> renew (identical key) -> revoke
        let ls_create = serde_json::json!({
            "meta": {
                "event_name": "subscription_created",
                "custom_data": { "external_id": "ls_sub_99", "days": 30 }
            },
            "data": { "id": "99", "attributes": { "user_email": "sponsor@example.com" } }
        })
        .to_string();
        let bad_sig_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/webhooks/sponsor")
                    .header("X-Webhook-Signature", "sha256=deadbeef")
                    .body(Body::from(ls_create.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_sig_res.status(), StatusCode::UNAUTHORIZED);

        let ls_sig = format!(
            "sha256={}",
            hex::encode(hmac_sha256(b"wh_secret_token", ls_create.as_bytes()))
        );
        let wh_create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/webhooks/sponsor")
                    .header("X-Webhook-Signature", ls_sig)
                    .body(Body::from(ls_create))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_create_res.status(), StatusCode::OK);
        let wh_create_json: serde_json::Value = serde_json::from_slice(
            &wh_create_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(wh_create_json["action"], "issued");
        let wh_key = wh_create_json["pro_key"].as_str().unwrap().to_string();
        let wh_exp1 = wh_create_json["expires_at"].as_i64().unwrap();

        let ls_renew = serde_json::json!({
            "meta": {
                "event_name": "subscription_payment_success",
                "custom_data": { "external_id": "ls_sub_99", "days": 30 }
            },
            "data": { "id": "inv_100", "attributes": { "subscription_id": 99 } }
        })
        .to_string();
        // Raw hex signature (without sha256= prefix) is also accepted
        let ls_renew_sig = hex::encode(hmac_sha256(b"wh_secret_token", ls_renew.as_bytes()));
        let wh_renew_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/webhooks/sponsor")
                    .header("X-Webhook-Signature", ls_renew_sig)
                    .body(Body::from(ls_renew))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_renew_res.status(), StatusCode::OK);
        let wh_renew_json: serde_json::Value =
            serde_json::from_slice(&wh_renew_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(wh_renew_json["action"], "extended");
        assert_eq!(wh_renew_json["pro_key"], wh_key);
        assert!(wh_renew_json["expires_at"].as_i64().unwrap() > wh_exp1);

        // Webhook-issued key authenticates cleanly
        let wh_render = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", wh_key.as_str())
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_render.status(), StatusCode::OK);

        // Cancel webhook revokes the key
        let ls_cancel = serde_json::json!({
            "meta": {
                "event_name": "subscription_cancelled",
                "custom_data": { "external_id": "ls_sub_99" }
            },
            "data": { "id": "99", "attributes": {} }
        })
        .to_string();
        let ls_cancel_sig = format!(
            "sha256={}",
            hex::encode(hmac_sha256(b"wh_secret_token", ls_cancel.as_bytes()))
        );
        let wh_cancel_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/webhooks/sponsor")
                    .header("X-Webhook-Signature", ls_cancel_sig)
                    .body(Body::from(ls_cancel))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_cancel_res.status(), StatusCode::OK);
        let wh_revoked_render = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", wh_key)
                    .body(Body::from(valid_bar))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(wh_revoked_render.status(), StatusCode::UNAUTHORIZED);

        // 4. Tiered JSON payload limit: >1 MiB (<4 MiB) rejected for Free, accepted for Pro; >4 MiB rejected for Pro
        let unlimited_cfg = ProKeyConfig {
            master_secret: "payload-secret".to_string(),
            static_keys: vec!["pro-payload-key".to_string()],
            free_rpm: 0,
            pro_rpm: 0,
            pro_max_json_bytes: 4_194_304,
            ..Default::default()
        };
        let payload_app = new_router_with_services(
            Arc::new(ShortLinkService::new(
                Arc::new(MemoryStore::new(8)),
                ShortLinkConfig::default(),
            )),
            Arc::new(ProKeyService::new_memory(unlimited_cfg)),
        );

        let large_text = "x".repeat(1_500_000);
        let payload_1_5m = serde_json::json!({
            "type": "bar",
            "width": 120,
            "height": 80,
            "sub_title_text": large_text,
            "x_axis_data": ["A", "B"],
            "series_list": [{"name": "S", "data": [10, 20]}]
        })
        .to_string();
        assert!(payload_1_5m.len() > 1_048_576 && payload_1_5m.len() < 4_194_304);

        let free_large = payload_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(payload_1_5m.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_large.status(), StatusCode::BAD_REQUEST);
        let free_large_json: serde_json::Value =
            serde_json::from_slice(&free_large.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(free_large_json["code"], "limit_exceeded");

        let pro_large = payload_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", "pro-payload-key")
                    .body(Body::from(payload_1_5m))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_large.status(), StatusCode::OK);
        let pro_svg = pro_large.into_body().collect().await.unwrap().to_bytes();
        assert!(pro_svg.starts_with(b"<svg"));

        // Over 4 MiB still rejected for Pro
        let huge_text = "y".repeat(4_300_000);
        let payload_4_3m = serde_json::json!({
            "type": "bar",
            "sub_title_text": huge_text,
            "x_axis_data": ["A"],
            "series_list": [{"name": "S", "data": [1]}]
        })
        .to_string();
        let pro_too_large = payload_app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("X-Pro-Key", "pro-payload-key")
                    .body(Body::from(payload_4_3m))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_too_large.status(), StatusCode::BAD_REQUEST);
        let pro_too_large_json: serde_json::Value = serde_json::from_slice(
            &pro_too_large
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(pro_too_large_json["code"], "limit_exceeded");
    }

    #[tokio::test]
    async fn watermark_badge_and_signed_url_end_to_end() {
        use crate::config::{ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::{ProKeyService, derive_signing_secret, sign_url_hmac};
        use crate::short_link::{MemoryStore, ShortLinkService};
        use tower::ServiceExt;

        let master = "f3-signed-url-master-secret".to_string();
        let pro_cfg = ProKeyConfig {
            master_secret: master.clone(),
            static_keys: vec!["pro-static-f3".to_string()],
            free_rpm: 0,
            pro_rpm: 0,
            pro_max_json_bytes: 4_194_304,
            ..Default::default()
        };
        let short_links = Arc::new(ShortLinkService::new(
            Arc::new(MemoryStore::new(64)),
            ShortLinkConfig::default(),
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(pro_cfg.clone()));

        let app_wm_on = new_router_with_all(
            short_links.clone(),
            pro_keys.clone(),
            NormalizeEnv::Runtime,
            WatermarkConfig {
                enabled: true,
                text: "vicanso".to_string(),
            },
        );
        let app_wm_off = new_router_with_all(
            short_links.clone(),
            pro_keys.clone(),
            NormalizeEnv::Runtime,
            WatermarkConfig {
                enabled: false,
                text: "vicanso".to_string(),
            },
        );
        let app_wm_custom = new_router_with_all(
            short_links,
            pro_keys.clone(),
            NormalizeEnv::Runtime,
            WatermarkConfig {
                enabled: true,
                text: "AcmeBI".to_string(),
            },
        );

        let bar_json = r#"{"type":"bar","width":400,"height":300,"x_axis_data":["Mon","Tue"],"series_list":[{"name":"S","data":[10,25]}]}"#;

        // 1. Free POST /api/charts/svg includes vector <path> watermark without literal >vicanso<
        let free_svg_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_svg_res.status(), StatusCode::OK);
        let free_svg = String::from_utf8(
            free_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_svg.contains("<g class=\"charts-wm\""));
        assert!(free_svg.contains("<path "));
        assert!(!free_svg.contains(">vicanso<"));

        // Watermark disabled (--no-watermark / enabled=false) omits badge
        let off_svg_res = app_wm_off
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(off_svg_res.status(), StatusCode::OK);
        let off_svg = String::from_utf8(
            off_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!off_svg.contains("charts-wm"));

        // Custom watermark text uses outline paths, never literal >AcmeBI<
        let custom_svg_res = app_wm_custom
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(custom_svg_res.status(), StatusCode::OK);
        let custom_svg = String::from_utf8(
            custom_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(custom_svg.contains("class=\"charts-wm\""));
        assert!(!custom_svg.contains(">AcmeBI<"));

        // Free POST /api/sources/convert?render=svg includes watermark; Pro omits it
        let sql_body = serde_json::json!({
            "format": "sql_ddl",
            "input": "CREATE TABLE items (id INT PRIMARY KEY, name TEXT);",
            "render": "svg"
        })
        .to_string();
        let free_src_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert")
                    .body(Body::from(sql_body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_src_res.status(), StatusCode::OK);
        let free_src_svg = String::from_utf8(
            free_src_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_src_svg.contains("class=\"charts-wm\""));

        let pro_src_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/sources/convert")
                    .header("X-Pro-Key", "pro-static-f3")
                    .body(Body::from(sql_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_src_res.status(), StatusCode::OK);
        let pro_src_svg = String::from_utf8(
            pro_src_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!pro_src_svg.contains("charts-wm"));

        // 2. Pro Key renders unwatermarked SVG/PNG/PDF; Free PNG/PDF differ from Pro PNG/PDF
        let issued = pro_keys.issue(Some("pro_f3"), "F3 User", 2).await.unwrap();
        let pro_key = issued.pro_key.clone();

        let pro_svg_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header("Authorization", format!("Bearer {pro_key}"))
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_svg_res.status(), StatusCode::OK);
        let pro_svg = String::from_utf8(
            pro_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!pro_svg.contains("charts-wm"));

        let free_png = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/png")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let pro_png = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/png")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(free_png.starts_with(b"\x89PNG"));
        assert!(pro_png.starts_with(b"\x89PNG"));
        assert_ne!(free_png, pro_png);

        let free_pdf = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/pdf")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let pro_pdf = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/pdf")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(free_pdf.starts_with(b"%PDF"));
        assert!(pro_pdf.starts_with(b"%PDF"));
        assert_ne!(free_pdf, pro_pdf);

        // 3. GET /api/charts ETag reflects watermark state (Free vs Pro vs disabled)
        let encoded_opts = urlencoding::encode(bar_json);
        let preview_uri = format!("/api/charts?opts={encoded_opts}&format=svg");
        let get_free = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(preview_uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_free.status(), StatusCode::OK);
        let etag_free = get_free.headers().get(header::ETAG).unwrap().clone();
        let get_free_svg = String::from_utf8(
            get_free
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(get_free_svg.contains("class=\"charts-wm\""));

        let get_pro = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(preview_uri.as_str())
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_pro.status(), StatusCode::OK);
        let etag_pro = get_pro.headers().get(header::ETAG).unwrap().clone();
        let get_pro_svg = String::from_utf8(
            get_pro
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!get_pro_svg.contains("charts-wm"));
        assert_ne!(etag_free, etag_pro);

        let get_off = app_wm_off
            .oneshot(
                Request::builder()
                    .uri(preview_uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_off.status(), StatusCode::OK);
        assert_eq!(get_off.headers().get(header::ETAG).unwrap(), &etag_pro);

        // 4. Stateless Signed URLs: anonymous minting rejected with 401 pro_key_required
        let anon_sign = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/signed-url")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anon_sign.status(), StatusCode::UNAUTHORIZED);
        let anon_json: serde_json::Value =
            serde_json::from_slice(&anon_sign.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(anon_json["code"], "pro_key_required");

        // Pro Key mints SVG Signed URL with ttl capped by key's expires_at
        let mint_svg = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/signed-url?format=svg&ttl=999999999")
                    .header("Host", "charts.example.com")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mint_svg.status(), StatusCode::OK);
        let mint_json: serde_json::Value =
            serde_json::from_slice(&mint_svg.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let signed_path = mint_json["path"].as_str().unwrap().to_string();
        let signed_url = mint_json["url"].as_str().unwrap().to_string();
        assert!(signed_url.starts_with("http://charts.example.com/api/charts?"));
        assert_eq!(mint_json["format"], "svg");
        assert_eq!(mint_json["scale"], 1.0);
        assert!(mint_json["expires_at"].as_i64().unwrap() <= issued.expires_at);

        // Unauthenticated GET of signed path renders clean unwatermarked SVG with CDN Cache-Control
        let signed_get = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(signed_path.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(signed_get.status(), StatusCode::OK);
        let signed_cc = signed_get
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(signed_cc.contains("public"));
        assert!(signed_cc.contains("s-maxage="));
        let signed_etag = signed_get.headers().get(header::ETAG).unwrap().clone();
        assert_ne!(signed_etag, etag_free);
        let signed_svg = String::from_utf8(
            signed_get
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!signed_svg.contains("charts-wm"));

        // Pro Key mints PNG@2x Signed URL and fetches unwatermarked PNG matching Pro PNG@2x
        let mint_png = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/signed-url?format=png&scale=2&ttl=300")
                    .header("X-Pro-Key", "pro-static-f3")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mint_png.status(), StatusCode::OK);
        let mint_png_json: serde_json::Value =
            serde_json::from_slice(&mint_png.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(mint_png_json["format"], "png");
        assert_eq!(mint_png_json["scale"], 2.0);
        let signed_png_path = mint_png_json["path"].as_str().unwrap();
        let signed_png_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(signed_png_path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(signed_png_res.status(), StatusCode::OK);
        let signed_png_bytes = signed_png_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let img = load(Cursor::new(&signed_png_bytes), ImageFormat::Png).unwrap();
        assert_eq!((img.width(), img.height()), (800, 600));
        let pro_png_2x = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/png?scale=2")
                    .header("X-Pro-Key", "pro-static-f3")
                    .body(Body::from(bar_json))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(signed_png_bytes, pro_png_2x);

        // 5. Tampered signed URL parameters rejected with 401 invalid_signature
        let tamper_cases = [
            signed_path.replace("format=svg", "format=png"),
            signed_path.replace("scale=1", "scale=2"),
            signed_path.replace("repair=true", "repair=false"),
            signed_path.replace("Mon", "Wed"),
        ];
        for tampered in tamper_cases {
            let res = app_wm_on
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(&tampered)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                StatusCode::UNAUTHORIZED,
                "tampered `{tampered}` must fail"
            );
            let err_json: serde_json::Value =
                serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(err_json["code"], "invalid_signature");
        }

        // Expired signature (validly signed past `exp`) rejected with 401 expired_signature
        let secret = derive_signing_secret(&master, "pro_f3").unwrap();
        let past_exp = jiff::Timestamp::now().as_second() - 120;
        let expired_sig = sign_url_hmac(&secret, bar_json, "svg", 1.0, true, past_exp);
        let expired_uri = format!(
            "/api/charts?opts={}&format=svg&scale=1&repair=true&pk=pro_f3&exp={past_exp}&sig={expired_sig}",
            urlencoding::encode(bar_json)
        );
        let expired_res = app_wm_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&expired_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(expired_res.status(), StatusCode::UNAUTHORIZED);
        let expired_json: serde_json::Value =
            serde_json::from_slice(&expired_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(expired_json["code"], "expired_signature");

        // Revoked signing key renders existing signed URL invalid immediately
        pro_keys.revoke("pro_f3").await.unwrap();
        let revoked_res = app_wm_on
            .oneshot(
                Request::builder()
                    .uri(signed_path.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoked_res.status(), StatusCode::UNAUTHORIZED);
        let revoked_json: serde_json::Value =
            serde_json::from_slice(&revoked_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(revoked_json["code"], "invalid_signature");
    }

    #[tokio::test]
    async fn short_link_f4_tiered_ttl_watermark_signed_read_and_privacy_end_to_end() {
        use crate::config::{ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::{ProKeyService, short_link_read_secret, sign_short_link_read_hmac};
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let master = "f4-short-link-master".to_string();
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
            master_secret: master.clone(),
            static_keys: vec!["pro-f4-static".to_string()],
            free_rpm: 0,
            pro_rpm: 0,
            ..Default::default()
        }));
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let sl_cfg = ShortLinkConfig::default(); // freeMaxTtl=86400, proDefaultTtl=2592000, proMaxTtl=7776000
        let short_links = Arc::new(ShortLinkService::new(store.clone(), sl_cfg));

        let wm_on = WatermarkConfig {
            enabled: true,
            text: "vicanso".to_string(),
        };
        let app = new_router_with_all(
            short_links.clone(),
            pro_keys.clone(),
            NormalizeEnv::Runtime,
            wm_on,
        );

        let key_owner = pro_keys.issue(Some("owner_1"), "Owner", 120).await.unwrap();
        let key_other = pro_keys.issue(Some("other_1"), "Other", 120).await.unwrap();
        let chart_body = r#"{"type":"bar","width":320,"height":200,"x_axis_data":["Q1","Q2"],"series_list":[{"name":"Rev","data":[42,84]}]}"#;

        // 1. Tiered TTL + creation-time watermark capture + default expose_meta
        let free_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&ttl=99999999")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_res.status(), StatusCode::OK);
        let free_created: serde_json::Value =
            serde_json::from_slice(&free_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(free_created["ttl"], 86_400);
        assert_eq!(free_created["watermarked"], true);
        assert_eq!(free_created["expose_meta"], true);
        assert_eq!(free_created["signed_read"], false);
        let free_id = free_created["id"].as_str().unwrap().to_string();

        // Pro default TTL = 30d (2_592_000) and default expose_meta = false, watermarked = false
        let pro_default_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .header("X-Pro-Key", key_owner.pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_default_res.status(), StatusCode::OK);
        let pro_created: serde_json::Value = serde_json::from_slice(
            &pro_default_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(pro_created["ttl"], 2_592_000);
        assert_eq!(pro_created["watermarked"], false);
        assert_eq!(pro_created["expose_meta"], false);
        let pro_id = pro_created["id"].as_str().unwrap().to_string();

        // Pro requested TTL > 90d clamps to proMaxTtl = 7_776_000
        let pro_clamp_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg&ttl=99999999")
                    .header("X-Pro-Key", key_owner.pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_clamp_res.status(), StatusCode::OK);
        let pro_clamped: serde_json::Value = serde_json::from_slice(
            &pro_clamp_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(pro_clamped["ttl"], 7_776_000);

        // 2. Watermark persisted on GET /s/{id}.svg & .png and reflected in ETag
        let free_svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{free_id}.svg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let free_etag = free_svg_res.headers().get(header::ETAG).unwrap().clone();
        let free_svg = String::from_utf8(
            free_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_svg.contains("class=\"charts-wm\""));
        assert!(free_svg.contains("<path "));
        assert!(!free_svg.contains(">vicanso<"));

        let pro_svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{pro_id}.svg"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let pro_etag = pro_svg_res.headers().get(header::ETAG).unwrap().clone();
        let pro_svg = String::from_utf8(
            pro_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!pro_svg.contains("charts-wm"));
        assert_ne!(free_etag, pro_etag);

        let free_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{free_id}.png"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let pro_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{pro_id}.png"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(free_png.starts_with(b"\x89PNG"));
        assert!(pro_png.starts_with(b"\x89PNG"));
        assert_ne!(free_png, pro_png);

        // 3. Metadata privacy (`expose_meta`)
        // Free default is public
        let free_meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{free_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_meta_res.status(), StatusCode::OK);

        // Pro default (expose_meta=false): anonymous and other Pro Key blocked (403); owner succeeds (200)
        for req in [
            Request::builder()
                .uri(format!("/api/charts/short-links/{pro_id}"))
                .body(Body::empty())
                .unwrap(),
            Request::builder()
                .uri(format!("/api/charts/short-links/{pro_id}"))
                .header("X-Pro-Key", key_other.pro_key.as_str())
                .body(Body::empty())
                .unwrap(),
        ] {
            let deny_res = app.clone().oneshot(req).await.unwrap();
            assert_eq!(deny_res.status(), StatusCode::FORBIDDEN);
            let deny_json: serde_json::Value =
                serde_json::from_slice(&deny_res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(deny_json["code"], "short_link_meta_private");
        }

        let owner_meta_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{pro_id}"))
                    .header("X-Pro-Key", key_owner.pro_key.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(owner_meta_res.status(), StatusCode::OK);

        // Free with ?expose_meta=false blocks even anonymous/Pro Key metadata access
        let free_priv_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?expose_meta=false")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_priv_res.status(), StatusCode::OK);
        let free_priv: serde_json::Value = serde_json::from_slice(
            &free_priv_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        let priv_id = free_priv["id"].as_str().unwrap();
        let priv_meta_deny = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{priv_id}"))
                    .header("X-Pro-Key", key_owner.pro_key.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(priv_meta_deny.status(), StatusCode::FORBIDDEN);

        // 4. Signed reads (`?signed_read=true`)
        let sr_create_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=png&signed_read=true&ttl=300")
                    .header("Host", "cdn.charts.local")
                    .header("X-Pro-Key", key_owner.pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sr_create_res.status(), StatusCode::OK);
        let sr_created: serde_json::Value = serde_json::from_slice(
            &sr_create_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(sr_created["signed_read"], true);
        let sr_id = sr_created["id"].as_str().unwrap();
        let sr_path = sr_created["path"].as_str().unwrap();
        assert!(sr_path.contains("exp=") && sr_path.contains("sig="));
        assert!(
            sr_created["url"]
                .as_str()
                .unwrap()
                .starts_with("http://cdn.charts.local/s/")
        );

        let query_suffix = sr_path.split_once('?').unwrap().1;
        let valid_png_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{sr_id}.png?{query_suffix}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(valid_png_res.status(), StatusCode::OK);
        let sr_png_bytes = valid_png_res
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(sr_png_bytes.starts_with(b"\x89PNG"));

        // Missing or tampered read signatures return 403 invalid_signature
        for bad_path in [
            format!("/s/{sr_id}.png"),
            format!("/s/{sr_id}.png?exp=9999999999&sig=0000"),
            format!(
                "/s/{sr_id}.png?{}",
                query_suffix.replacen("sig=", "sig=ff", 1)
            ),
        ] {
            let bad_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(&bad_path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                bad_res.status(),
                StatusCode::FORBIDDEN,
                "expected 403 for {bad_path}"
            );
            let bad_json: serde_json::Value =
                serde_json::from_slice(&bad_res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(bad_json["code"], "invalid_signature");
        }

        // Valid signature over past `exp` returns 403 expired_signature
        let secret = short_link_read_secret(&master);
        let past_exp = Timestamp::now().as_second() - 30;
        let expired_sig = sign_short_link_read_hmac(&secret, sr_id, past_exp);
        let exp_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{sr_id}.png?exp={past_exp}&sig={expired_sig}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exp_res.status(), StatusCode::FORBIDDEN);
        let exp_json: serde_json::Value =
            serde_json::from_slice(&exp_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(exp_json["code"], "expired_signature");

        // 5. Expired record returns 404 on both /s/{id} and /api/charts/short-links/{id},
        // and purge_expired physically deletes unvisited expired entries.
        let mut short_ids = Vec::new();
        for _ in 0..2 {
            let short_lived_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/short-links?ttl=1&expose_meta=false")
                        .body(Body::from(chart_body))
                        .unwrap(),
                )
                .await
                .unwrap();
            let short_lived: serde_json::Value = serde_json::from_slice(
                &short_lived_res
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes(),
            )
            .unwrap();
            short_ids.push(short_lived["id"].as_str().unwrap().to_string());
        }
        tokio::time::sleep(std::time::Duration::from_millis(1150)).await;

        let sl_id = &short_ids[0];
        for expired_endpoint in [
            format!("/s/{sl_id}"),
            format!("/api/charts/short-links/{sl_id}"),
        ] {
            let nf = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(&expired_endpoint)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(nf.status(), StatusCode::NOT_FOUND);
        }
        assert_eq!(short_links.purge_expired().await.unwrap(), 1);
        assert!(store.get(&short_ids[1]).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn presets_and_inline_template_render_end_to_end() {
        use crate::config::{ChartsConfig, ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::ProKeyService;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
            master_secret: "f5-template-master".to_string(),
            free_rpm: 0,
            pro_rpm: 0,
            ..Default::default()
        }));
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let norm_env = NormalizeEnv::Fixed {
            config: ChartsConfig::default(),
            loaded_fonts: vec!["Roboto".to_string(), "Noto Sans SC".to_string()],
        };
        let app = new_router_with_all(
            short_links,
            pro_keys.clone(),
            norm_env,
            WatermarkConfig {
                enabled: true,
                text: "vicanso".to_string(),
            },
        );
        let pro = pro_keys
            .issue(Some("tpl_pro"), "Tpl Pro", 30)
            .await
            .unwrap();

        // 1. GET /api/presets lists all 4 builtins; GET /api/presets/{name} returns template or 404
        let list_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/presets")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_res.status(), StatusCode::OK);
        let list_json: serde_json::Value =
            serde_json::from_slice(&list_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let presets = list_json["presets"].as_array().unwrap();
        for expected in [
            "weekly_kpi",
            "daily_inspection",
            "sql_insight",
            "billing_statement",
        ] {
            let found = presets.iter().find(|p| p["id"] == expected).unwrap();
            assert!(!found["description"]["en"].as_str().unwrap().is_empty());
            assert!(!found["description"]["zh"].as_str().unwrap().is_empty());
            assert!(found["template"].is_null());

            let detail_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/presets/{expected}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(detail_res.status(), StatusCode::OK);
            let detail: serde_json::Value =
                serde_json::from_slice(&detail_res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert!(detail["template"].is_object());

            // Render every builtin with its sample_data to PDF (Pro)
            let render_pdf = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/templates/render")
                        .header("X-Pro-Key", pro.pro_key.as_str())
                        .body(Body::from(
                            serde_json::json!({
                                "preset": expected,
                                "data": detail["sample_data"],
                                "format": "pdf"
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(render_pdf.status(), StatusCode::OK);
            assert_eq!(
                render_pdf.headers().get(header::CONTENT_TYPE).unwrap(),
                mime::APPLICATION_PDF.as_ref()
            );
            let pdf_bytes = render_pdf.into_body().collect().await.unwrap().to_bytes();
            assert!(pdf_bytes.starts_with(b"%PDF"));
        }

        let missing_preset = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/presets/does_not_exist")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_preset.status(), StatusCode::NOT_FOUND);
        let missing_preset_json: serde_json::Value = serde_json::from_slice(
            &missing_preset
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(missing_preset_json["code"], "preset_not_found");

        // 2. Inline template with special chars, CJK, numeric repair, and Free watermark vs Pro unwatermarked
        let inline_req = serde_json::json!({
            "template": {
                "type": "bar",
                "width": "400",
                "height": 260,
                "title_text": "营收 \"Q1\" \\ {{label}}",
                "legend_show": { "$var": "show_legend" },
                "x_axis_data": { "$var": "cats" },
                "series_list": [{ "name": "销量", "data": { "$var": "vals" } }]
            },
            "data": {
                "label": "Line1\nLine2 \"Quote\"",
                "show_legend": false,
                "cats": ["北京", "上海"],
                "vals": [100, 220]
            },
            "format": "svg"
        })
        .to_string();

        let free_svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .body(Body::from(inline_req.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_svg_res.status(), StatusCode::OK);
        assert_eq!(
            free_svg_res.headers().get("x-charts-auto-font").unwrap(),
            "Noto Sans SC"
        );
        assert!(
            free_svg_res
                .headers()
                .get("x-charts-applied-fixes")
                .is_some()
        );
        let free_svg = String::from_utf8(
            free_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_svg.contains("class=\"charts-wm\""));

        let pro_svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(inline_req))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_svg_res.status(), StatusCode::OK);
        let pro_svg = String::from_utf8(
            pro_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!pro_svg.contains("charts-wm"));

        // 3. Error codes: missing variable -> 400 missing_template_var, unknown preset -> 404, both -> 400
        let missing_var_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "weekly_kpi",
                            "data": { "title": "Only Title" }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_var_res.status(), StatusCode::BAD_REQUEST);
        let missing_var_json: serde_json::Value = serde_json::from_slice(
            &missing_var_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(missing_var_json["code"], "missing_template_var");

        let unknown_preset_render = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .body(Body::from(
                        serde_json::json!({ "preset": "nope", "data": {} }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unknown_preset_render.status(), StatusCode::NOT_FOUND);

        let both_err = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "weekly_kpi",
                            "template": { "type": "bar" },
                            "data": {}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(both_err.status(), StatusCode::BAD_REQUEST);

        // 4. output: "short_link" creates working /s/{id}.png respecting watermark + signed_read + expose_meta
        let kpi_detail: serde_json::Value = serde_json::from_slice(
            &app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/presets/weekly_kpi")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        let sample_data = kpi_detail["sample_data"].clone();

        let free_sl_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "weekly_kpi",
                            "data": sample_data.clone(),
                            "format": "png",
                            "output": "short_link",
                            "expose_meta": false,
                            "signed_read": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_sl_res.status(), StatusCode::OK);
        let free_sl: serde_json::Value =
            serde_json::from_slice(&free_sl_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(free_sl["watermarked"], true);
        assert_eq!(free_sl["expose_meta"], false);
        assert_eq!(free_sl["signed_read"], true);
        let free_sl_id = free_sl["id"].as_str().unwrap();
        let free_sl_query = free_sl["path"].as_str().unwrap().split_once('?').unwrap().1;

        // Unsigned /s/{id}.png rejected 403; signed /s/{id}.png returns PNG
        let unsigned_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{free_sl_id}.png"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unsigned_res.status(), StatusCode::FORBIDDEN);

        let signed_free_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{free_sl_id}.png?{free_sl_query}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(signed_free_png.starts_with(b"\x89PNG"));

        let pro_sl_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "weekly_kpi",
                            "data": sample_data,
                            "format": "png",
                            "output": "short_link"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_sl_res.status(), StatusCode::OK);
        let pro_sl: serde_json::Value =
            serde_json::from_slice(&pro_sl_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(pro_sl["watermarked"], false);
        assert_eq!(pro_sl["expose_meta"], false);
        let pro_sl_id = pro_sl["id"].as_str().unwrap();

        let pro_sl_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{pro_sl_id}.png"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(pro_sl_png.starts_with(b"\x89PNG"));
        assert_ne!(signed_free_png, pro_sl_png);
    }

    #[tokio::test]
    async fn markdown_report_endpoints_pdf_tall_cards_templates_and_short_links_end_to_end() {
        use crate::config::{ChartsConfig, ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::ProKeyService;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
            master_secret: "f6-report-master".to_string(),
            free_rpm: 0,
            pro_rpm: 0,
            ..Default::default()
        }));
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(store, ShortLinkConfig::default()));
        let app = new_router_with_all(
            short_links,
            pro_keys.clone(),
            NormalizeEnv::Fixed {
                config: ChartsConfig::default(),
                loaded_fonts: vec!["Roboto".to_string(), "Noto Sans SC".to_string()],
            },
            WatermarkConfig {
                enabled: true,
                text: "vicanso".to_string(),
            },
        );
        let pro = pro_keys
            .issue(Some("rep_pro"), "Rep Pro", 30)
            .await
            .unwrap();

        let report_md = r#"# 季度研发运维报告

核心总结：**稳定运行**，*延迟可控*，`P99 < 45ms`。

> [!IMPORTANT]
> 本季度全部服务满足 SLA 指标。

```bar
{"width":420,"height":240,"x_axis_data":["一月","二月","三月"],"series_list":[{"name":"请求量","data":[120,180,240]}]}
```

| 服务 | 状态 | 延迟 |
| --- | :---: | ---: |
| gateway | OK | 12ms |
| report | OK | 35ms |

---

## 系统拓扑

```mermaid
flowchart LR
  User --> API --> Engine
```
"#;

        // 1. Multi-page PDF Free vs Pro watermark
        let free_pdf_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": report_md,
                            "title": "Q2 Ops Report",
                            "format": "pdf"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_pdf_res.status(), StatusCode::OK);
        assert_eq!(
            free_pdf_res.headers().get(header::CONTENT_TYPE).unwrap(),
            mime::APPLICATION_PDF.as_ref()
        );
        assert_eq!(
            free_pdf_res.headers().get("x-charts-auto-font").unwrap(),
            "Noto Sans SC"
        );
        let free_pages: usize = free_pdf_res
            .headers()
            .get("x-charts-page-count")
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(free_pages >= 2);
        let free_pdf = free_pdf_res.into_body().collect().await.unwrap().to_bytes();
        assert!(free_pdf.starts_with(b"%PDF-"));
        assert!(
            free_pdf
                .windows(b"/Type /Page\n".len())
                .filter(|w| *w == b"/Type /Page\n")
                .count()
                >= 2
                || free_pdf
                    .windows(b"/Type /Page ".len())
                    .filter(|w| *w == b"/Type /Page ")
                    .count()
                    >= 2
                || free_pdf
                    .windows(b"/Count 2".len())
                    .any(|w| w == b"/Count 2")
        );

        let pro_pdf_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": report_md,
                            "title": "Q2 Ops Report",
                            "format": "pdf"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pro_pdf_res.status(), StatusCode::OK);
        let pro_pdf = pro_pdf_res.into_body().collect().await.unwrap().to_bytes();
        assert!(pro_pdf.starts_with(b"%PDF-"));
        assert_ne!(free_pdf, pro_pdf);

        // 2. Continuous tall card PNG & SVG (raw text/markdown Content-Type supported)
        let free_svg_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render?format=svg&title=RawCard")
                    .header(header::CONTENT_TYPE, "text/markdown; charset=utf-8")
                    .body(Body::from(report_md))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_svg_res.status(), StatusCode::OK);
        let free_svg = String::from_utf8(
            free_svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_svg.contains("class=\"charts-wm\""));
        assert!(free_svg.contains("id=\"rep_c0\""));
        assert!(free_svg.contains("id=\"rep_c1\""));
        assert!(free_svg.contains("id=\"rep_c2\""));

        let free_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render?format=png")
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .body(Body::from(report_md))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let pro_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render?format=png")
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(report_md))
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert!(free_png.starts_with(b"\x89PNG"));
        assert!(pro_png.starts_with(b"\x89PNG"));
        assert_ne!(free_png, pro_png);

        // 3. Raw HTML rejected with 400 unsupported_report_syntax & 1-based line number
        let bad_html_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": "# Ok\n\nStill ok\n<div id=\"bad\">nope</div>\n"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_html_res.status(), StatusCode::BAD_REQUEST);
        let bad_html_json: serde_json::Value =
            serde_json::from_slice(&bad_html_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(bad_html_json["code"], "unsupported_report_syntax");
        assert!(
            bad_html_json["message"]
                .as_str()
                .unwrap()
                .contains("line 4")
        );

        // 4. Exceeding max charts (> 24) returns 400 limit_exceeded
        let mut too_many_charts = String::from("# Overflow\n\n");
        for i in 0..25 {
            too_many_charts.push_str(&format!(
                "```mermaid\nflowchart LR\n  A{i} --> B{i}\n```\n\n"
            ));
        }
        let limit_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .body(Body::from(
                        serde_json::json!({ "markdown": too_many_charts }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(limit_res.status(), StatusCode::BAD_REQUEST);
        let limit_json: serde_json::Value =
            serde_json::from_slice(&limit_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(limit_json["code"], "limit_exceeded");

        // 5. Short-link report creation -> /s/{id}.pdf & /s/{id}.png honor expose_meta & signed_read
        let sl_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": report_md,
                            "title": "ShortLink Report",
                            "format": "pdf",
                            "output": "short_link",
                            "signed_read": true,
                            "expose_meta": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sl_res.status(), StatusCode::OK);
        let sl_json: serde_json::Value =
            serde_json::from_slice(&sl_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(sl_json["watermarked"], false);
        assert_eq!(sl_json["expose_meta"], false);
        assert_eq!(sl_json["signed_read"], true);
        let sl_id = sl_json["id"].as_str().unwrap();
        let sl_q = sl_json["path"].as_str().unwrap().split_once('?').unwrap().1;

        // Metadata privacy enforced for anonymous, allowed for owner
        let meta_deny = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/charts/short-links/{sl_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(meta_deny.status(), StatusCode::FORBIDDEN);

        let sl_pdf = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{sl_id}.pdf?{sl_q}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sl_pdf.status(), StatusCode::OK);
        assert!(
            sl_pdf
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"%PDF-")
        );

        let sl_png = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/s/{sl_id}.png?{sl_q}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(sl_png.status(), StatusCode::OK);
        assert!(
            sl_png
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"\x89PNG")
        );

        // 6. POST /api/templates/render with inline Markdown template -> multi-page PDF
        let inline_md_tpl = "# {{title}}\n\n```bar\n{\"width\":380,\"height\":220,\"x_axis_data\":{{$json:x}},\"series_list\":{{$json:s}}}\n```\n\n---\n\n## Details\n\n| K | V |\n|---|---:|\n{{#each rows}}\n| {{k}} | {{v}} |\n{{/each}}\n";
        let tpl_pdf_res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .header("X-Pro-Key", pro.pro_key.as_str())
                    .body(Body::from(
                        serde_json::json!({
                            "template": inline_md_tpl,
                            "data": {
                                "title": "Template PDF Report",
                                "x": ["A", "B"],
                                "s": [{ "name": "Hits", "data": [10, 20] }],
                                "rows": [{ "k": "cpu", "v": "42%" }]
                            },
                            "format": "pdf"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tpl_pdf_res.status(), StatusCode::OK);
        assert!(
            tpl_pdf_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"%PDF-")
        );
    }

    #[tokio::test]
    async fn openapi_json_resolves_server_url_and_schemas() {
        use crate::config::ShortLinkConfig;
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(32));
        let short_links = Arc::new(ShortLinkService::new(
            store.clone(),
            ShortLinkConfig {
                base_url: String::new(),
                ..Default::default()
            },
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig::default()));
        let app = new_router_with_services(short_links, pro_keys.clone());

        let fallback_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fallback_res.status(), StatusCode::OK);
        assert_eq!(
            fallback_res.headers().get(header::VARY).unwrap(),
            "host, x-forwarded-proto"
        );
        let fallback_json: serde_json::Value =
            serde_json::from_slice(&fallback_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(fallback_json["openapi"], "3.1.0");
        assert_eq!(fallback_json["servers"][0]["url"], "http://127.0.0.1:5000");
        assert_eq!(
            fallback_json["components"]["securitySchemes"]["BearerAuth"]["scheme"],
            "bearer"
        );

        let forwarded_res = app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .header(header::HOST, "charts.example.com")
                    .header("x-forwarded-proto", "https")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forwarded_res.status(), StatusCode::OK);
        let forwarded_json: serde_json::Value = serde_json::from_slice(
            &forwarded_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(
            forwarded_json["servers"][0]["url"],
            "https://charts.example.com"
        );
        assert!(forwarded_json["paths"]["/api/charts/png"]["post"].is_object());
        assert!(forwarded_json["paths"]["/api/reports/render"]["post"].is_object());

        let configured_links = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                base_url: "https://configured.example.com".to_string(),
                ..Default::default()
            },
        ));
        let configured_app = new_router_with_services(configured_links, pro_keys);
        let configured_res = configured_app
            .oneshot(
                Request::builder()
                    .uri("/openapi.json")
                    .header(header::HOST, "ignored-host.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(configured_res.status(), StatusCode::OK);
        let configured_json: serde_json::Value = serde_json::from_slice(
            &configured_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes(),
        )
        .unwrap();
        assert_eq!(
            configured_json["servers"][0]["url"],
            "https://configured.example.com"
        );
    }

    #[tokio::test]
    async fn http_isolated_chart_env_scopes_themes_maps_and_etags() {
        use crate::config::{ChartsConfig, ShortLinkConfig};
        use crate::short_link::{MemoryStore, ShortLinkStore};
        use tower::ServiceExt;

        let mut chart_env = charts_rs::ChartEnv::new();
        let mut custom_theme = (*charts_rs::get_theme("light")).clone();
        custom_theme.background_color = "#102030".into();
        custom_theme.is_light = false;
        chart_env.add_theme("env_only_brand", custom_theme);
        chart_env
            .register_geo_json(
                "env_only_island",
                serde_json::json!({
                    "type": "FeatureCollection",
                    "features": [{
                        "type": "Feature",
                        "properties": {"name": "IsleAlpha"},
                        "geometry": {
                            "type": "Polygon",
                            "coordinates": [[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]]]
                        }
                    }]
                }),
            )
            .unwrap();

        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(32));
        let short_links = Arc::new(ShortLinkService::new(
            store.clone(),
            ShortLinkConfig::default(),
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig::default()));
        let scoped_env = NormalizeEnv::with_chart_env(ChartsConfig::default(), chart_env);
        let scoped_app = new_router_with_all(
            short_links.clone(),
            pro_keys.clone(),
            scoped_env,
            WatermarkConfig::default(),
        );
        let default_app = new_router_with_all(
            short_links,
            pro_keys,
            NormalizeEnv::Runtime,
            WatermarkConfig::default(),
        );

        let info_res = scoped_app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/basic-info")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(info_res.status(), StatusCode::OK);
        let info_json: serde_json::Value =
            serde_json::from_slice(&info_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(
            info_json["themes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "env_only_brand")
        );
        assert!(
            info_json["maps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m == "env_only_island")
        );

        let map_payload = serde_json::json!({
            "type": "map",
            "theme": "env_only_brand",
            "geo_json": "env_only_island",
            "data": [["IsleAlpha", 42]]
        })
        .to_string();

        let val_res = scoped_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/validate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(map_payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(val_res.status(), StatusCode::OK);
        let val_json: serde_json::Value =
            serde_json::from_slice(&val_res.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(val_json["valid"], true);
        assert!(val_json["issues"].as_array().unwrap().is_empty());

        let svg_res = scoped_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(map_payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(svg_res.status(), StatusCode::OK);
        let svg_text = String::from_utf8(
            svg_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(svg_text.to_ascii_lowercase().contains("#102030"));

        let png_res = scoped_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/png")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(map_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(png_res.status(), StatusCode::OK);
        assert!(
            png_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"\x89PNG")
        );

        let bar_opts = urlencoding::encode(
            r#"{"type":"bar","x_axis_data":["A"],"series_list":[{"name":"S","data":[1]}]}"#,
        );
        let preview_uri = format!("/api/charts?opts={bar_opts}");
        let scoped_preview = scoped_app
            .oneshot(
                Request::builder()
                    .uri(&preview_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let default_preview = default_app
            .oneshot(
                Request::builder()
                    .uri(&preview_uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(scoped_preview.status(), StatusCode::OK);
        assert_eq!(default_preview.status(), StatusCode::OK);
        assert_ne!(
            scoped_preview.headers().get(header::ETAG).unwrap(),
            default_preview.headers().get(header::ETAG).unwrap()
        );

        assert!(
            !charts_rs::list_registered_themes()
                .iter()
                .any(|t| t == "env_only_brand")
        );
        assert!(
            !charts_rs::list_geo_json()
                .iter()
                .any(|m| m == "env_only_island")
        );
    }

    #[tokio::test]
    async fn fixed_short_link_upsert_ownership_and_cache_revalidation() {
        use crate::config::{ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::ProKeyService;
        use crate::short_link::MemoryStore;
        use tower::ServiceExt;

        let store = Arc::new(MemoryStore::new(64));
        let short_links = Arc::new(ShortLinkService::new(
            store,
            ShortLinkConfig {
                store: "memory".to_string(),
                default_ttl: 3600,
                max_ttl: 7200,
                free_max_ttl: 3600,
                pro_default_ttl: 86_400,
                pro_max_ttl: 7_776_000,
                max_entries: 64,
                base_url: "https://charts.example.com".to_string(),
            },
        ));
        let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
            master_secret: "fixed-link-master".to_string(),
            free_rpm: 0,
            pro_rpm: 0,
            ..Default::default()
        }));
        let key_a = pro_keys
            .issue(Some("owner_a"), "Owner A", 30)
            .await
            .unwrap();
        let key_b = pro_keys
            .issue(Some("owner_b"), "Owner B", 30)
            .await
            .unwrap();
        let app = new_router_with_services_and_watermark(
            short_links,
            pro_keys,
            WatermarkConfig {
                enabled: true,
                text: "vicanso".to_string(),
            },
        );

        let chart_v1 = r#"{"type":"bar","width":240,"height":140,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[10,20]}]}"#;
        let chart_v2 = r#"{"type":"bar","width":240,"height":140,"x_axis_data":["A","B"],"series_list":[{"name":"S","data":[95,12]}]}"#;

        // 1. Anonymous PUT rejected with 401 pro_key_required
        let anon_put = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/daily-kpi?format=png")
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anon_put.status(), StatusCode::UNAUTHORIZED);
        let anon_json: serde_json::Value =
            serde_json::from_slice(&anon_put.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(anon_json["code"], "pro_key_required");

        // 2. Invalid IDs rejected with 400 invalid_short_link_id
        for bad_id in ["ab", "bad.png"] {
            let bad_res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri(format!("/api/charts/short-links/{bad_id}?format=png"))
                        .header("X-Pro-Key", key_a.pro_key.as_str())
                        .body(Body::from(chart_v1))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST, "{bad_id}");
            let bad_json: serde_json::Value =
                serde_json::from_slice(&bad_res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(bad_json["code"], "invalid_short_link_id");
        }

        // 3. Pro Key A creates fixed link (revision 1, updated: false)
        let put1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/daily-kpi?format=png")
                    .header("Authorization", format!("Bearer {}", key_a.pro_key))
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put1.status(), StatusCode::OK);
        let put1_json: serde_json::Value =
            serde_json::from_slice(&put1.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(put1_json["id"], "daily-kpi");
        assert_eq!(put1_json["revision"], 1);
        assert_eq!(put1_json["is_fixed"], true);
        assert_eq!(put1_json["updated"], false);
        assert_eq!(put1_json["watermarked"], false);
        assert_eq!(put1_json["expose_meta"], false);

        // 4. GET /s/daily-kpi.png serves must-revalidate cache header & ETag 304
        let get1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/daily-kpi.png")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get1.status(), StatusCode::OK);
        assert_eq!(
            get1.headers().get(header::CACHE_CONTROL).unwrap(),
            "public, max-age=60, must-revalidate"
        );
        let etag1 = get1.headers().get(header::ETAG).unwrap().clone();
        let bytes1 = get1.into_body().collect().await.unwrap().to_bytes();
        assert!(bytes1.starts_with(b"\x89PNG"));

        let get1_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/daily-kpi.png")
                    .header(header::IF_NONE_MATCH, etag1.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get1_304.status(), StatusCode::NOT_MODIFIED);

        // 5. Same-second PUT by Pro Key A increments revision and busts ETag
        let put2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/daily-kpi?format=png")
                    .header("X-Pro-Key", key_a.pro_key.as_str())
                    .body(Body::from(chart_v2))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put2.status(), StatusCode::OK);
        let put2_json: serde_json::Value =
            serde_json::from_slice(&put2.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(put2_json["revision"], 2);
        assert_eq!(put2_json["is_fixed"], true);
        assert_eq!(put2_json["updated"], true);

        let get2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/daily-kpi.png")
                    .header(header::IF_NONE_MATCH, etag1.clone())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get2.status(), StatusCode::OK);
        let etag2 = get2.headers().get(header::ETAG).unwrap().clone();
        let bytes2 = get2.into_body().collect().await.unwrap().to_bytes();
        assert_ne!(etag2, etag1);
        assert_ne!(bytes2, bytes1);

        // 6. Pro Key B cannot overwrite Pro Key A's active fixed short link
        let put_other = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/daily-kpi?format=png")
                    .header("X-Pro-Key", key_b.pro_key.as_str())
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_other.status(), StatusCode::FORBIDDEN);
        let other_json: serde_json::Value =
            serde_json::from_slice(&put_other.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(other_json["code"], "short_link_forbidden");

        // 7. Anonymous POST short link cannot be overwritten via PUT, whereas Pro Key A's POST link can
        let anon_post = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        let anon_post_json: serde_json::Value =
            serde_json::from_slice(&anon_post.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let anon_id = anon_post_json["id"].as_str().unwrap();
        assert_eq!(anon_post_json["is_fixed"], false);
        let put_anon = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/charts/short-links/{anon_id}?format=svg"))
                    .header("X-Pro-Key", key_a.pro_key.as_str())
                    .body(Body::from(chart_v2))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_anon.status(), StatusCode::FORBIDDEN);

        let pro_post = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/short-links?format=svg")
                    .header("X-Pro-Key", key_a.pro_key.as_str())
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        let pro_post_json: serde_json::Value =
            serde_json::from_slice(&pro_post.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let pro_post_id = pro_post_json["id"].as_str().unwrap();
        let put_pro_post = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri(format!("/api/charts/short-links/{pro_post_id}?format=png"))
                    .header("X-Pro-Key", key_a.pro_key.as_str())
                    .body(Body::from(chart_v2))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(put_pro_post.status(), StatusCode::OK);
        let put_pro_json: serde_json::Value =
            serde_json::from_slice(&put_pro_post.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(put_pro_json["revision"], 2);
        assert_eq!(put_pro_json["is_fixed"], true);
        assert_eq!(put_pro_json["updated"], true);

        // 8. Expired fixed short link can be reclaimed by Pro Key B
        let short_lived = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/exp-fixed?ttl=1")
                    .header("X-Pro-Key", key_a.pro_key.as_str())
                    .body(Body::from(chart_v1))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(short_lived.status(), StatusCode::OK);
        tokio::time::sleep(std::time::Duration::from_millis(1150)).await;
        let reclaim = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/exp-fixed")
                    .header("X-Pro-Key", key_b.pro_key.as_str())
                    .body(Body::from(chart_v2))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reclaim.status(), StatusCode::OK);
        let reclaim_json: serde_json::Value =
            serde_json::from_slice(&reclaim.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(reclaim_json["revision"], 1);
        assert_eq!(reclaim_json["updated"], false);
    }

    #[tokio::test]
    async fn white_label_branding_gating_signed_urls_and_no_watermark_unlock() {
        use crate::config::{ProKeyConfig, ShortLinkConfig, WatermarkConfig};
        use crate::pro_key::ProKeyService;
        use crate::short_link::MemoryStore;
        use tower::ServiceExt;

        let make_app = |wm_enabled: bool| async move {
            let store = Arc::new(MemoryStore::new(64));
            let short_links = Arc::new(ShortLinkService::new(
                store,
                ShortLinkConfig {
                    store: "memory".to_string(),
                    default_ttl: 3600,
                    max_ttl: 7200,
                    free_max_ttl: 3600,
                    pro_default_ttl: 86_400,
                    pro_max_ttl: 7_776_000,
                    max_entries: 64,
                    base_url: "https://charts.example.com".to_string(),
                },
            ));
            let pro_keys = Arc::new(ProKeyService::new_memory(ProKeyConfig {
                master_secret: "brand-master-secret".to_string(),
                free_rpm: 0,
                pro_rpm: 0,
                ..Default::default()
            }));
            let issued = pro_keys
                .issue(Some("brand_pro"), "Brand Pro", 30)
                .await
                .unwrap();
            let app = new_router_with_services_and_watermark(
                short_links,
                pro_keys,
                WatermarkConfig {
                    enabled: wm_enabled,
                    text: "vicanso".to_string(),
                },
            );
            (app, issued.pro_key)
        };

        let (app_on, pro_key) = make_app(true).await;
        let chart_body = r#"{"type":"bar","width":280,"height":180,"x_axis_data":["Mon","Tue"],"series_list":[{"name":"S","data":[12,30]}]}"#;

        // 1. WATERMARK_ENABLED=true blocks Free custom branding (including empty string & direct markdown_report footer bypass)
        for (method, uri, body) in [
            ("POST", "/api/charts/svg?watermark_text=Acme", chart_body),
            ("POST", "/api/charts/svg?watermark_text=", chart_body),
            (
                "POST",
                "/api/charts/svg",
                r#"{"type":"bar","watermark_text":"Acme","x_axis_data":["A"],"series_list":[{"name":"S","data":[1]}]}"#,
            ),
            (
                "POST",
                "/api/reports/render",
                r##"{"markdown":"# Title\n\nBody","format":"svg","footer_text":"FreeFooter"}"##,
            ),
            (
                "POST",
                "/api/charts/short-links",
                r##"{"type":"markdown_report","markdown":"# Title\n\nBody","footer_text":"FreeBypass"}"##,
            ),
        ] {
            let res = app_on
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
            let err_json: serde_json::Value =
                serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(err_json["code"], "pro_key_required");
        }

        // 2. Pro Key brand validation rejects >64 chars and control chars
        let too_long = "a".repeat(65);
        for bad_wm in [too_long.as_str(), "bad\nline"] {
            let bad_res = app_on
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/charts/svg")
                        .header("X-Pro-Key", pro_key.as_str())
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            serde_json::json!({
                                "type": "bar",
                                "watermark_text": bad_wm,
                                "x_axis_data": ["A"],
                                "series_list": [{"name": "S", "data": [1]}]
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);
            let bad_json: serde_json::Value =
                serde_json::from_slice(&bad_res.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(bad_json["code"], "invalid_brand_text");
        }

        // 3. Pro Key custom watermark_text across direct SVG, fixed short link, report, and template
        let direct_wm = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg?watermark_text=Acme%20%E6%95%B0%E6%8D%AE")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(direct_wm.status(), StatusCode::OK);
        let direct_svg = String::from_utf8(
            direct_wm
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(direct_svg.contains("class=\"charts-wm\""));
        assert!(!direct_svg.contains(">vicanso<"));

        let fixed_wm = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/charts/short-links/branded-kpi?format=svg&watermark_text=BrandShort")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fixed_wm.status(), StatusCode::OK);
        let fixed_json: serde_json::Value =
            serde_json::from_slice(&fixed_wm.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(fixed_json["watermarked"], true);
        assert_eq!(fixed_json["watermark_text"], "BrandShort");
        let fetched_fixed = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/branded-kpi.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let fetched_svg = String::from_utf8(
            fetched_fixed
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(fetched_svg.contains("class=\"charts-wm\""));

        let report_res = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .header("X-Pro-Key", pro_key.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": "# Ops\n\nSummary body.",
                            "format": "svg",
                            "watermark_text": "BrandReport",
                            "footer_text": "内部日报 · Acme"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(report_res.status(), StatusCode::OK);
        let report_svg = String::from_utf8(
            report_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(report_svg.contains("class=\"charts-wm\""));
        assert!(report_svg.contains("内部日报 · Acme"));

        let report_sl = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .header("X-Pro-Key", pro_key.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": "# Ops\n\nSummary body.",
                            "format": "pdf",
                            "short_link_id": "branded-report",
                            "watermark_text": "BrandPDF",
                            "footer_text": "Acme PDF Footer"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(report_sl.status(), StatusCode::OK);
        let report_sl_json: serde_json::Value =
            serde_json::from_slice(&report_sl.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(report_sl_json["id"], "branded-report");
        assert_eq!(report_sl_json["is_fixed"], true);

        let report_sl_pdf = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/branded-report.pdf")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            report_sl_pdf
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .starts_with(b"%PDF-")
        );
        let report_sl_svg = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/s/branded-report.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let report_sl_svg_str = String::from_utf8(
            report_sl_svg
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(report_sl_svg_str.contains("Acme PDF Footer"));
        assert!(report_sl_svg_str.contains("class=\"charts-wm\""));

        let tpl_chart_ok = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .header("X-Pro-Key", pro_key.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "sql_insight",
                            "format": "svg",
                            "watermark_text": "TplBrand",
                            "data": {
                                "query_name": "ARR",
                                "summary": "SELECT 1",
                                "metric_label": "USD",
                                "categories": ["CN"],
                                "values": [100]
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tpl_chart_ok.status(), StatusCode::OK);
        let tpl_svg = String::from_utf8(
            tpl_chart_ok
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(tpl_svg.contains("class=\"charts-wm\""));

        let tpl_bad_footer = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/templates/render")
                    .header("X-Pro-Key", pro_key.as_str())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "preset": "sql_insight",
                            "format": "svg",
                            "footer_text": "OnlyForMarkdown",
                            "data": {
                                "query_name": "ARR",
                                "summary": "SELECT 1",
                                "metric_label": "USD",
                                "categories": ["CN"],
                                "values": [100]
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tpl_bad_footer.status(), StatusCode::BAD_REQUEST);

        // 4. Signed URL v2 binds watermark_text in HMAC and rejects tampering/stripping/injection
        let mint_wm = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/signed-url?format=svg&watermark_text=BrandX")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mint_wm.status(), StatusCode::OK);
        let mint_wm_json: serde_json::Value =
            serde_json::from_slice(&mint_wm.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(mint_wm_json["watermark_text"], "BrandX");
        let wm_path = mint_wm_json["path"].as_str().unwrap();
        assert!(wm_path.contains("&wm=BrandX"));

        let fetch_wm = app_on
            .clone()
            .oneshot(Request::builder().uri(wm_path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(fetch_wm.status(), StatusCode::OK);
        let fetch_wm_svg = String::from_utf8(
            fetch_wm
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(fetch_wm_svg.contains("class=\"charts-wm\""));

        let tampered_wm = wm_path.replace("&wm=BrandX", "&wm=BrandY");
        let stripped_wm = wm_path.replace("&wm=BrandX", "");
        for bad_path in [tampered_wm, stripped_wm] {
            let bad_fetch = app_on
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(&bad_path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad_fetch.status(), StatusCode::UNAUTHORIZED);
            let bad_json: serde_json::Value =
                serde_json::from_slice(&bad_fetch.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            assert_eq!(bad_json["code"], "invalid_signature");
        }

        let mint_plain = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/signed-url?format=svg")
                    .header("X-Pro-Key", pro_key.as_str())
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let mint_plain_json: serde_json::Value =
            serde_json::from_slice(&mint_plain.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let injected_wm = format!("{}&wm=BrandX", mint_plain_json["path"].as_str().unwrap());
        let injected_res = app_on
            .clone()
            .oneshot(
                Request::builder()
                    .uri(&injected_wm)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(injected_res.status(), StatusCode::UNAUTHORIZED);

        // 5. Self-hosted --no-watermark (WATERMARK_ENABLED=false) unlocks custom branding without Pro Key
        let (app_off, _) = make_app(false).await;
        let free_chart = app_off
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/charts/svg?watermark_text=Internal%20BI")
                    .body(Body::from(chart_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_chart.status(), StatusCode::OK);
        let free_chart_svg = String::from_utf8(
            free_chart
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_chart_svg.contains("class=\"charts-wm\""));

        let free_report = app_off
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/reports/render")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "markdown": "# Self Hosted\n\nBody.",
                            "format": "svg",
                            "watermark_text": "Internal BI",
                            "footer_text": "Internal Ops"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(free_report.status(), StatusCode::OK);
        let free_report_svg = String::from_utf8(
            free_report
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(free_report_svg.contains("class=\"charts-wm\""));
        assert!(free_report_svg.contains("Internal Ops"));
    }
}
