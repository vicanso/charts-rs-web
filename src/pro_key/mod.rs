use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use jiff::Timestamp;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::{
    ProKeyConfig, must_new_database_config, must_new_pro_key_config, must_new_redis_config,
    must_new_short_link_config,
};
use crate::error::HttpError;
#[cfg(any(feature = "postgres-store", feature = "mysql-store"))]
use crate::short_link::SqlDialect;
use crate::short_link::{ShortLinkBackendKind, resolve_backend_kind};

#[cfg(feature = "redis-store")]
pub mod redis_store;
#[cfg(any(feature = "postgres-store", feature = "mysql-store"))]
pub mod sqlx_store;

const SECS_PER_DAY: i64 = 86_400;
const MAX_KEY_ALLOCATION_ATTEMPTS: usize = 5;
const DEFAULT_MAX_RATE_BUCKETS: usize = 16_384;

pub type ProKeyFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Constant-time byte slice equality without short-circuiting on content mismatches.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

/// RFC 2104 HMAC-SHA256 implemented directly over `sha2::Sha256`.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    outer.finalize().into()
}

pub fn is_valid_key_id(key_id: &str) -> bool {
    (1..=64).contains(&key_id.len())
        && key_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Format a Pro Key (`ck_pro_<key_id>_<mac16>`) using `HMAC-SHA256(master_secret, "key:" || key_id)`.
pub fn format_pro_key(master_secret: &str, key_id: &str) -> String {
    let msg = format!("key:{key_id}");
    let mac = hmac_sha256(master_secret.as_bytes(), msg.as_bytes());
    let mac_hex = hex::encode(mac);
    format!("ck_pro_{key_id}_{}", &mac_hex[..16])
}

/// Parse `ck_pro_<key_id>_<mac16>` into `(key_id, mac16)`.
pub fn parse_pro_key(raw: &str) -> Option<(&str, &str)> {
    let rest = raw.strip_prefix("ck_pro_")?;
    let (key_id, mac16) = rest.rsplit_once('_')?;
    if !is_valid_key_id(key_id)
        || mac16.len() != 16
        || !mac16.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some((key_id, mac16))
}

/// Verify `raw` against `master_secret` in constant time and return `key_id` on match.
pub fn verify_pro_key_mac(master_secret: &str, raw: &str) -> Option<String> {
    if master_secret.is_empty() {
        return None;
    }
    let (key_id, provided_mac16) = parse_pro_key(raw)?;
    let expected_msg = format!("key:{key_id}");
    let expected_mac = hmac_sha256(master_secret.as_bytes(), expected_msg.as_bytes());
    let expected_hex = hex::encode(expected_mac);
    let provided_lower = provided_mac16.to_ascii_lowercase();
    if constant_time_eq(provided_lower.as_bytes(), &expected_hex.as_bytes()[..16]) {
        Some(key_id.to_string())
    } else {
        None
    }
}

/// Derive a deterministic signing secret (`cks_<hex>`) for `key_id`.
pub fn derive_signing_secret(master_secret: &str, key_id: &str) -> Result<String, String> {
    if master_secret.is_empty() {
        return Err("PROKEY_MASTERSECRET is not configured".to_string());
    }
    if !is_valid_key_id(key_id) {
        return Err(format!("invalid key_id `{key_id}`"));
    }
    let msg = format!("sign:{key_id}");
    let digest = hmac_sha256(master_secret.as_bytes(), msg.as_bytes());
    Ok(format!("cks_{}", hex::encode(digest)))
}

pub fn generate_key_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| format!("failed to generate key_id: {e}"))?;
    Ok(format!("pk_{}", hex::encode(bytes)))
}

pub fn deterministic_webhook_key_id(provider: &str, external_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"charts-rs-web:webhook:");
    hasher.update(provider.as_bytes());
    hasher.update(b":");
    hasher.update(external_id.as_bytes());
    let digest = hasher.finalize();
    format!("sp_{}", &hex::encode(digest)[..16])
}

/// Build the canonical string signed by stateless Signed URLs (`签名直链`).
pub fn canonical_signed_url_message(
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
) -> String {
    format!(
        "v1\n{}\n{}\n{}\n{}\n{}",
        format.trim().to_ascii_lowercase(),
        scale,
        repair,
        exp,
        opts
    )
}

/// Build the canonical string signed by stateless Signed URLs, supporting optional custom `watermark_text` (`v2`).
pub fn canonical_signed_url_message_with_wm(
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
    watermark_text: Option<&str>,
) -> String {
    let custom_wm = watermark_text.map(str::trim).filter(|s| !s.is_empty());
    match custom_wm {
        None => canonical_signed_url_message(opts, format, scale, repair, exp),
        Some(wm) => format!(
            "v2\n{}\n{}\n{}\n{}\n{}\n{}",
            format.trim().to_ascii_lowercase(),
            scale,
            repair,
            exp,
            wm,
            opts
        ),
    }
}

/// Compute hex-encoded HMAC-SHA256 signature for a stateless Signed URL.
#[cfg(test)]
pub fn sign_url_hmac(
    signing_secret: &str,
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
) -> String {
    let msg = canonical_signed_url_message(opts, format, scale, repair, exp);
    hex::encode(hmac_sha256(signing_secret.as_bytes(), msg.as_bytes()))
}

/// Compute hex-encoded HMAC-SHA256 signature for a stateless Signed URL with optional custom `watermark_text`.
pub fn sign_url_hmac_with_wm(
    signing_secret: &str,
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
    watermark_text: Option<&str>,
) -> String {
    let msg =
        canonical_signed_url_message_with_wm(opts, format, scale, repair, exp, watermark_text);
    hex::encode(hmac_sha256(signing_secret.as_bytes(), msg.as_bytes()))
}

/// Verify a stateless Signed URL hex signature in constant time.
#[cfg(test)]
pub fn verify_signed_url_hmac(
    signing_secret: &str,
    sig_hex: &str,
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
) -> bool {
    verify_signed_url_hmac_with_wm(
        signing_secret,
        sig_hex,
        opts,
        format,
        scale,
        repair,
        exp,
        None,
    )
}

/// Verify a stateless Signed URL hex signature in constant time with optional custom `watermark_text`.
#[allow(clippy::too_many_arguments)]
pub fn verify_signed_url_hmac_with_wm(
    signing_secret: &str,
    sig_hex: &str,
    opts: &str,
    format: &str,
    scale: f32,
    repair: bool,
    exp: i64,
    watermark_text: Option<&str>,
) -> bool {
    let Ok(provided) = hex::decode(sig_hex.trim()) else {
        return false;
    };
    let msg =
        canonical_signed_url_message_with_wm(opts, format, scale, repair, exp, watermark_text);
    let expected = hmac_sha256(signing_secret.as_bytes(), msg.as_bytes());
    constant_time_eq(&provided, &expected)
}

/// Derive a 32-byte HMAC signing key for short-link signed reads (`?signed_read=true`),
/// falling back to a cryptographically random process-wide ephemeral secret in dev/tests
/// when `PROKEY_MASTERSECRET` is unset.
pub fn short_link_read_secret(master_secret: &str) -> [u8; 32] {
    static EPHEMERAL_READ_SECRET: OnceLock<[u8; 32]> = OnceLock::new();
    if !master_secret.is_empty() {
        return hmac_sha256(
            master_secret.as_bytes(),
            b"charts-rs-web:short-link-read:v1",
        );
    }
    *EPHEMERAL_READ_SECRET.get_or_init(|| {
        let mut buf = [0u8; 32];
        if getrandom::fill(&mut buf).is_err() {
            let ts = Timestamp::now().as_nanosecond().to_le_bytes();
            buf[..16].copy_from_slice(&ts);
            buf[16..].copy_from_slice(&ts);
        }
        buf
    })
}

/// Build the canonical string signed by short-link read tokens (`GET /s/{id}?exp=...&sig=...`).
pub fn canonical_short_link_read_message(short_id: &str, exp: i64) -> String {
    format!("short-read:v1\n{short_id}\n{exp}")
}

/// Compute hex-encoded HMAC-SHA256 signature for short-link signed reads.
pub fn sign_short_link_read_hmac(secret: &[u8], short_id: &str, exp: i64) -> String {
    let msg = canonical_short_link_read_message(short_id, exp);
    hex::encode(hmac_sha256(secret, msg.as_bytes()))
}

/// Verify short-link read HMAC-SHA256 signature in constant time.
pub fn verify_short_link_read_hmac(secret: &[u8], sig_hex: &str, short_id: &str, exp: i64) -> bool {
    let Ok(provided) = hex::decode(sig_hex.trim()) else {
        return false;
    };
    let msg = canonical_short_link_read_message(short_id, exp);
    let expected = hmac_sha256(secret, msg.as_bytes());
    constant_time_eq(&provided, &expected)
}

/// Verify `X-Webhook-Signature` (raw hex or `sha256=<hex>`) against `webhook_secret` and `body`.
pub fn verify_webhook_signature(secret: &str, signature_header: &str, body: &[u8]) -> bool {
    if secret.is_empty() {
        return false;
    }
    let trimmed = signature_header.trim();
    let hex_part = if let Some(rest) = trimmed
        .strip_prefix("sha256=")
        .or_else(|| trimmed.strip_prefix("SHA256="))
    {
        rest.trim()
    } else {
        trimmed
    };
    let Ok(provided) = hex::decode(hex_part) else {
        return false;
    };
    let expected = hmac_sha256(secret.as_bytes(), body);
    constant_time_eq(&provided, &expected)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProKeyRecord {
    pub key_id: String,
    pub expires_at: i64,
    pub label: String,
    pub revoked: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IssuedProKey {
    pub pro_key: String,
    pub key_id: String,
    pub signing_secret: String,
    pub expires_at: i64,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProKeyInspection {
    pub valid: bool,
    pub status: &'static str,
    pub key_id: Option<String>,
    pub expires_at: Option<i64>,
    pub revoked: bool,
    pub label: String,
}

/// Pluggable asynchronous storage abstraction for Pro Key expiration and revocation state.
pub trait ProKeyStore: Send + Sync {
    fn backend_name(&self) -> &'static str {
        "custom"
    }

    fn insert<'a>(&'a self, record: &'a ProKeyRecord) -> ProKeyFuture<'a, Result<bool, String>>;

    fn get<'a>(&'a self, key_id: &'a str)
    -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>>;

    fn extend<'a>(
        &'a self,
        key_id: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>>;

    /// Atomically insert a new active record or extend/un-revoke an existing record;
    /// returns `(record, created)` where `created` is `true` iff newly inserted.
    fn upsert_extend<'a>(
        &'a self,
        key_id: &'a str,
        label: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<(ProKeyRecord, bool), String>>;

    fn revoke<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>>;
}

/// In-memory [`ProKeyStore`] used for dev/self-hosted defaults and unit tests.
#[derive(Default)]
pub struct MemoryProKeyStore {
    entries: RwLock<HashMap<String, ProKeyRecord>>,
}

impl MemoryProKeyStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl ProKeyStore for MemoryProKeyStore {
    fn backend_name(&self) -> &'static str {
        "memory"
    }

    fn insert<'a>(&'a self, record: &'a ProKeyRecord) -> ProKeyFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let mut map = self.entries.write();
            if map.contains_key(&record.key_id) {
                return Ok(false);
            }
            map.insert(record.key_id.clone(), record.clone());
            Ok(true)
        })
    }

    fn get<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move { Ok(self.entries.read().get(key_id).cloned()) })
    }

    fn extend<'a>(
        &'a self,
        key_id: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            let mut map = self.entries.write();
            let Some(rec) = map.get_mut(key_id) else {
                return Ok(None);
            };
            rec.expires_at = rec.expires_at.max(now).saturating_add(duration_secs);
            Ok(Some(rec.clone()))
        })
    }

    fn upsert_extend<'a>(
        &'a self,
        key_id: &'a str,
        label: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<(ProKeyRecord, bool), String>> {
        Box::pin(async move {
            let mut map = self.entries.write();
            if let Some(rec) = map.get_mut(key_id) {
                rec.expires_at = rec.expires_at.max(now).saturating_add(duration_secs);
                rec.revoked = false;
                if !label.is_empty() {
                    rec.label = label.to_string();
                }
                return Ok((rec.clone(), false));
            }
            let rec = ProKeyRecord {
                key_id: key_id.to_string(),
                expires_at: now.saturating_add(duration_secs),
                label: label.to_string(),
                revoked: false,
                created_at: now,
            };
            map.insert(key_id.to_string(), rec.clone());
            Ok((rec, true))
        })
    }

    fn revoke<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            let mut map = self.entries.write();
            let Some(rec) = map.get_mut(key_id) else {
                return Ok(None);
            };
            rec.revoked = true;
            Ok(Some(rec.clone()))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AuthTier {
    #[default]
    Free,
    Pro {
        key_id: String,
    },
}

impl AuthTier {
    pub fn is_pro(&self) -> bool {
        matches!(self, Self::Pro { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProKeyAuthError {
    Invalid(String),
    Expired,
    Backend(String),
}

impl From<ProKeyAuthError> for HttpError {
    fn from(value: ProKeyAuthError) -> Self {
        match value {
            ProKeyAuthError::Invalid(msg) => HttpError {
                message: msg,
                category: "auth".to_string(),
                code: "invalid_pro_key".to_string(),
                status: 401,
                extra: None,
            },
            ProKeyAuthError::Expired => HttpError {
                message: "pro key has expired".to_string(),
                category: "auth".to_string(),
                code: "expired_pro_key".to_string(),
                status: 401,
                extra: None,
            },
            ProKeyAuthError::Backend(msg) => HttpError {
                message: msg,
                category: "auth".to_string(),
                code: "pro_key_store_error".to_string(),
                status: 500,
                extra: None,
            },
        }
    }
}

pub struct ProKeyService {
    store: Arc<dyn ProKeyStore>,
    config: ProKeyConfig,
}

impl ProKeyService {
    pub fn new(store: Arc<dyn ProKeyStore>, config: ProKeyConfig) -> Self {
        Self { store, config }
    }

    pub fn new_memory(config: ProKeyConfig) -> Self {
        Self::new(Arc::new(MemoryProKeyStore::new()), config)
    }

    pub async fn from_env_config() -> Result<Self, String> {
        let pro_cfg = must_new_pro_key_config();
        let short_cfg = must_new_short_link_config();
        let redis_cfg = must_new_redis_config();
        let db_cfg = must_new_database_config();

        let kind = match resolve_backend_kind(&short_cfg, &redis_cfg, &db_cfg) {
            Ok(kind) => kind,
            Err(err) => {
                tracing::warn!(error = %err, "pro-key store falling back to memory backend");
                return Ok(Self::new_memory(pro_cfg));
            }
        };

        let store: Arc<dyn ProKeyStore> = match kind {
            ShortLinkBackendKind::Memory => Arc::new(MemoryProKeyStore::new()),
            ShortLinkBackendKind::Redis => {
                #[cfg(feature = "redis-store")]
                {
                    Arc::new(redis_store::RedisProKeyStore::connect(&redis_cfg).await?)
                }
                #[cfg(not(feature = "redis-store"))]
                {
                    tracing::warn!(
                        "Redis requested for pro-key store without `redis-store` feature; falling back to memory"
                    );
                    Arc::new(MemoryProKeyStore::new())
                }
            }
            ShortLinkBackendKind::Postgres => {
                #[cfg(feature = "postgres-store")]
                {
                    Arc::new(
                        sqlx_store::SqlxProKeyStore::connect(SqlDialect::Postgres, &db_cfg).await?,
                    )
                }
                #[cfg(not(feature = "postgres-store"))]
                {
                    tracing::warn!(
                        "PostgreSQL requested for pro-key store without `postgres-store` feature; falling back to memory"
                    );
                    Arc::new(MemoryProKeyStore::new())
                }
            }
            ShortLinkBackendKind::MySql => {
                #[cfg(feature = "mysql-store")]
                {
                    Arc::new(
                        sqlx_store::SqlxProKeyStore::connect(SqlDialect::MySql, &db_cfg).await?,
                    )
                }
                #[cfg(not(feature = "mysql-store"))]
                {
                    tracing::warn!(
                        "MySQL requested for pro-key store without `mysql-store` feature; falling back to memory"
                    );
                    Arc::new(MemoryProKeyStore::new())
                }
            }
        };

        Ok(Self::new(store, pro_cfg))
    }

    pub fn backend_name(&self) -> &'static str {
        self.store.backend_name()
    }

    pub fn config(&self) -> &ProKeyConfig {
        &self.config
    }

    fn check_static_key(&self, raw_key: &str) -> Option<String> {
        let matched = self
            .config
            .static_keys
            .iter()
            .find(|candidate| constant_time_eq(raw_key.as_bytes(), candidate.as_bytes()))?;
        let digest = Sha256::digest(matched.as_bytes());
        Some(format!("static_{}", &hex::encode(digest)[..12]))
    }

    fn is_active_static_key_id(&self, key_id: &str) -> bool {
        self.config.static_keys.iter().any(|candidate| {
            let digest = Sha256::digest(candidate.as_bytes());
            let expected = format!("static_{}", &hex::encode(digest)[..12]);
            constant_time_eq(key_id.as_bytes(), expected.as_bytes())
        })
    }

    /// Resolve `(signing_secret, optional_key_expires_at)` for an active `key_id`
    /// (`AuthTier::Pro { key_id }`), rejecting revoked or expired keys.
    pub async fn active_signing_secret(
        &self,
        key_id: &str,
    ) -> Result<(String, Option<i64>), ProKeyAuthError> {
        let clean_id = key_id.trim();
        if clean_id.is_empty() {
            return Err(ProKeyAuthError::Invalid("invalid pro key".to_string()));
        }
        if self.config.master_secret.is_empty() {
            return Err(ProKeyAuthError::Invalid(
                "PROKEY_MASTERSECRET is not configured".to_string(),
            ));
        }

        if self.is_active_static_key_id(clean_id) {
            let secret = derive_signing_secret(&self.config.master_secret, clean_id)
                .map_err(ProKeyAuthError::Invalid)?;
            return Ok((secret, None));
        }

        let Some(record) = self
            .store
            .get(clean_id)
            .await
            .map_err(ProKeyAuthError::Backend)?
        else {
            return Err(ProKeyAuthError::Invalid("invalid pro key".to_string()));
        };

        if record.revoked {
            return Err(ProKeyAuthError::Invalid(
                "pro key has been revoked".to_string(),
            ));
        }

        let now = Timestamp::now().as_second();
        if now >= record.expires_at {
            return Err(ProKeyAuthError::Expired);
        }

        let secret = derive_signing_secret(&self.config.master_secret, &record.key_id)
            .map_err(ProKeyAuthError::Invalid)?;
        Ok((secret, Some(record.expires_at)))
    }

    pub async fn authenticate(&self, raw_key: &str) -> Result<AuthTier, ProKeyAuthError> {
        let trimmed = raw_key.trim();
        if trimmed.is_empty() {
            return Err(ProKeyAuthError::Invalid("invalid pro key".to_string()));
        }

        if let Some(static_id) = self.check_static_key(trimmed) {
            return Ok(AuthTier::Pro { key_id: static_id });
        }

        let Some(key_id) = verify_pro_key_mac(&self.config.master_secret, trimmed) else {
            return Err(ProKeyAuthError::Invalid("invalid pro key".to_string()));
        };

        let Some(record) = self
            .store
            .get(&key_id)
            .await
            .map_err(ProKeyAuthError::Backend)?
        else {
            return Err(ProKeyAuthError::Invalid("invalid pro key".to_string()));
        };

        if record.revoked {
            return Err(ProKeyAuthError::Invalid(
                "pro key has been revoked".to_string(),
            ));
        }

        let now = Timestamp::now().as_second();
        if now >= record.expires_at {
            return Err(ProKeyAuthError::Expired);
        }

        Ok(AuthTier::Pro { key_id })
    }

    pub async fn issue(
        &self,
        key_id_opt: Option<&str>,
        label: &str,
        days: i64,
    ) -> Result<IssuedProKey, HttpError> {
        if self.config.master_secret.is_empty() {
            return Err(HttpError {
                message: "PROKEY_MASTERSECRET is not configured".to_string(),
                category: "pro_key".to_string(),
                code: "master_secret_missing".to_string(),
                status: 500,
                extra: None,
            });
        }
        let duration_secs = days
            .checked_mul(SECS_PER_DAY)
            .filter(|&d| d > 0)
            .ok_or_else(|| {
                HttpError::new_with_category("days must be a positive integer", "pro_key")
            })?;

        let now = Timestamp::now().as_second();
        let expires_at = now.saturating_add(duration_secs);

        if let Some(explicit_id) = key_id_opt.map(str::trim).filter(|s| !s.is_empty()) {
            if !is_valid_key_id(explicit_id) {
                return Err(HttpError::new_with_category(
                    "invalid key_id; expected 1..=64 ASCII alphanumeric, '_' or '-'",
                    "pro_key",
                ));
            }
            let record = ProKeyRecord {
                key_id: explicit_id.to_string(),
                expires_at,
                label: label.trim().to_string(),
                revoked: false,
                created_at: now,
            };
            let inserted = self
                .store
                .insert(&record)
                .await
                .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
            if !inserted {
                return Err(HttpError {
                    message: format!("key_id `{explicit_id}` already exists"),
                    category: "pro_key".to_string(),
                    code: "key_exists".to_string(),
                    status: 409,
                    extra: None,
                });
            }
            let pro_key = format_pro_key(&self.config.master_secret, explicit_id);
            let signing_secret = derive_signing_secret(&self.config.master_secret, explicit_id)
                .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
            return Ok(IssuedProKey {
                pro_key,
                key_id: explicit_id.to_string(),
                signing_secret,
                expires_at,
                label: record.label,
            });
        }

        for _ in 0..MAX_KEY_ALLOCATION_ATTEMPTS {
            let candidate = generate_key_id()
                .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
            let record = ProKeyRecord {
                key_id: candidate.clone(),
                expires_at,
                label: label.trim().to_string(),
                revoked: false,
                created_at: now,
            };
            let inserted = self
                .store
                .insert(&record)
                .await
                .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
            if inserted {
                let pro_key = format_pro_key(&self.config.master_secret, &candidate);
                let signing_secret = derive_signing_secret(&self.config.master_secret, &candidate)
                    .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
                return Ok(IssuedProKey {
                    pro_key,
                    key_id: candidate,
                    signing_secret,
                    expires_at,
                    label: record.label,
                });
            }
        }

        Err(HttpError::new_with_category_status(
            "failed to allocate unique key_id",
            "pro_key",
            500,
        ))
    }

    pub async fn extend(&self, key_id: &str, days: i64) -> Result<ProKeyRecord, HttpError> {
        let clean_id = resolve_key_id_arg(key_id)?;
        let duration_secs = days
            .checked_mul(SECS_PER_DAY)
            .filter(|&d| d > 0)
            .ok_or_else(|| {
                HttpError::new_with_category("days must be a positive integer", "pro_key")
            })?;
        let now = Timestamp::now().as_second();
        self.store
            .extend(&clean_id, duration_secs, now)
            .await
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?
            .ok_or_else(|| HttpError {
                message: format!("pro key `{clean_id}` not found"),
                category: "pro_key".to_string(),
                code: "not_found".to_string(),
                status: 404,
                extra: None,
            })
    }

    pub async fn revoke(&self, key_id: &str) -> Result<ProKeyRecord, HttpError> {
        let clean_id = resolve_key_id_arg(key_id)?;
        self.store
            .revoke(&clean_id)
            .await
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?
            .ok_or_else(|| HttpError {
                message: format!("pro key `{clean_id}` not found"),
                category: "pro_key".to_string(),
                code: "not_found".to_string(),
                status: 404,
                extra: None,
            })
    }

    pub async fn inspect_key(&self, raw_key: &str) -> Result<ProKeyInspection, HttpError> {
        let trimmed = raw_key.trim();
        if let Some(static_id) = self.check_static_key(trimmed) {
            return Ok(ProKeyInspection {
                valid: true,
                status: "static",
                key_id: Some(static_id),
                expires_at: None,
                revoked: false,
                label: "static".to_string(),
            });
        }
        let Some(key_id) = verify_pro_key_mac(&self.config.master_secret, trimmed) else {
            return Ok(ProKeyInspection {
                valid: false,
                status: "invalid",
                key_id: parse_pro_key(trimmed).map(|(id, _)| id.to_string()),
                expires_at: None,
                revoked: false,
                label: String::new(),
            });
        };
        self.inspect_by_id(&key_id).await
    }

    pub async fn inspect_by_id(&self, key_id: &str) -> Result<ProKeyInspection, HttpError> {
        let clean_id = key_id.trim();
        let Some(record) = self
            .store
            .get(clean_id)
            .await
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?
        else {
            return Ok(ProKeyInspection {
                valid: false,
                status: "not_found",
                key_id: Some(clean_id.to_string()),
                expires_at: None,
                revoked: false,
                label: String::new(),
            });
        };
        let now = Timestamp::now().as_second();
        let (valid, status) = if record.revoked {
            (false, "revoked")
        } else if now >= record.expires_at {
            (false, "expired")
        } else {
            (true, "active")
        };
        Ok(ProKeyInspection {
            valid,
            status,
            key_id: Some(record.key_id),
            expires_at: Some(record.expires_at),
            revoked: record.revoked,
            label: record.label,
        })
    }

    pub async fn issue_or_extend_webhook(
        &self,
        provider: &str,
        external_id: &str,
        label: &str,
        days: i64,
    ) -> Result<(IssuedProKey, bool), HttpError> {
        if self.config.master_secret.is_empty() {
            return Err(HttpError {
                message: "PROKEY_MASTERSECRET is not configured".to_string(),
                category: "pro_key".to_string(),
                code: "master_secret_missing".to_string(),
                status: 500,
                extra: None,
            });
        }
        let duration_secs = days
            .checked_mul(SECS_PER_DAY)
            .filter(|&d| d > 0)
            .ok_or_else(|| {
                HttpError::new_with_category("days must be a positive integer", "pro_key")
            })?;
        let key_id = deterministic_webhook_key_id(provider, external_id);
        let now = Timestamp::now().as_second();
        let (record, created) = self
            .store
            .upsert_extend(&key_id, label.trim(), duration_secs, now)
            .await
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
        let pro_key = format_pro_key(&self.config.master_secret, &record.key_id);
        let signing_secret = derive_signing_secret(&self.config.master_secret, &record.key_id)
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))?;
        Ok((
            IssuedProKey {
                pro_key,
                key_id: record.key_id,
                signing_secret,
                expires_at: record.expires_at,
                label: record.label,
            },
            created,
        ))
    }

    pub async fn revoke_webhook(
        &self,
        provider: &str,
        external_id: &str,
    ) -> Result<Option<ProKeyRecord>, HttpError> {
        let key_id = deterministic_webhook_key_id(provider, external_id);
        self.store
            .revoke(&key_id)
            .await
            .map_err(|e| HttpError::new_with_category_status(&e, "pro_key", 500))
    }
}

fn resolve_key_id_arg(raw: &str) -> Result<String, HttpError> {
    let trimmed = raw.trim();
    if let Some((key_id, _)) = parse_pro_key(trimmed) {
        return Ok(key_id.to_string());
    }
    if is_valid_key_id(trimmed) {
        return Ok(trimmed.to_string());
    }
    Err(HttpError::new_with_category(
        "invalid key_id or pro_key",
        "pro_key",
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookAction {
    IssueOrExtend { days: i64 },
    Revoke,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SponsorWebhookEvent {
    pub provider: String,
    pub external_id: String,
    pub label: String,
    pub action: WebhookAction,
}

fn value_as_non_empty_id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn value_as_positive_days(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().filter(|&d| d > 0),
        Value::String(s) => s.trim().parse::<i64>().ok().filter(|&d| d > 0),
        _ => None,
    }
}

/// Parse LemonSqueezy, Polar.sh, 爱发电 (Afdian), or unified sponsor webhook payloads.
pub fn parse_sponsor_webhook(payload: &Value) -> Result<SponsorWebhookEvent, String> {
    // 1. LemonSqueezy: `{ "meta": { "event_name": "..." }, "data": { ... } }`
    if let Some(meta) = payload.get("meta").and_then(|v| v.as_object())
        && let Some(event_name) = meta.get("event_name").and_then(|v| v.as_str())
    {
        let data = payload.get("data");
        let attrs = data.and_then(|d| d.get("attributes"));
        let custom = meta.get("custom_data");
        let external_id = value_as_non_empty_id(custom.and_then(|c| c.get("external_id")))
            .or_else(|| value_as_non_empty_id(attrs.and_then(|a| a.get("subscription_id"))))
            .or_else(|| value_as_non_empty_id(attrs.and_then(|a| a.get("order_id"))))
            .or_else(|| value_as_non_empty_id(data.and_then(|d| d.get("id"))))
            .ok_or_else(|| "lemonsqueezy payload missing external_id / data.id".to_string())?;
        let label = value_as_non_empty_id(attrs.and_then(|a| a.get("user_email")))
            .or_else(|| value_as_non_empty_id(attrs.and_then(|a| a.get("user_name"))))
            .unwrap_or_else(|| "lemonsqueezy".to_string());
        let event_lower = event_name.trim().to_ascii_lowercase();
        let action = match event_lower.as_str() {
            "subscription_cancelled"
            | "subscription_expired"
            | "order_refunded"
            | "subscription_payment_refunded" => WebhookAction::Revoke,
            "order_created"
            | "subscription_created"
            | "subscription_payment_success"
            | "subscription_resumed"
            | "subscription_unpaused" => {
                let default_days = if attrs
                    .and_then(|a| a.get("variant_name").or_else(|| a.get("product_name")))
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| {
                        let lower = s.to_ascii_lowercase();
                        lower.contains("year") || lower.contains("annual")
                    }) {
                    365
                } else {
                    30
                };
                let days = value_as_positive_days(custom.and_then(|c| c.get("days")))
                    .unwrap_or(default_days);
                WebhookAction::IssueOrExtend { days }
            }
            "subscription_updated" => {
                let status = attrs
                    .and_then(|a| a.get("status"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(status.as_str(), "cancelled" | "expired" | "unpaid") {
                    WebhookAction::Revoke
                } else {
                    let days =
                        value_as_positive_days(custom.and_then(|c| c.get("days"))).unwrap_or(30);
                    WebhookAction::IssueOrExtend { days }
                }
            }
            other => return Err(format!("unsupported lemonsqueezy event `{other}`")),
        };
        return Ok(SponsorWebhookEvent {
            provider: "lemonsqueezy".to_string(),
            external_id,
            label,
            action,
        });
    }

    // 2. 爱发电 (Afdian): `{ "ec": 200, "data": { "type": "order", "order": { ... } } }`
    if let Some(order) = payload
        .get("data")
        .and_then(|d| d.get("order"))
        .and_then(|o| o.as_object())
    {
        let external_id = value_as_non_empty_id(order.get("user_id"))
            .or_else(|| value_as_non_empty_id(order.get("out_trade_no")))
            .ok_or_else(|| "afdian payload missing user_id / out_trade_no".to_string())?;
        let label = value_as_non_empty_id(order.get("plan_title"))
            .or_else(|| value_as_non_empty_id(order.get("user_id")))
            .unwrap_or_else(|| "afdian".to_string());
        let data_type = payload
            .get("data")
            .and_then(|d| d.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("order")
            .to_ascii_lowercase();
        let status_ok = order
            .get("status")
            .and_then(|v| v.as_i64())
            .is_none_or(|s| s == 2);
        let action = if data_type == "refund" || !status_ok {
            WebhookAction::Revoke
        } else {
            let months = value_as_positive_days(order.get("month")).unwrap_or(1);
            let days = value_as_positive_days(order.get("days"))
                .unwrap_or_else(|| months.saturating_mul(30));
            WebhookAction::IssueOrExtend { days }
        };
        return Ok(SponsorWebhookEvent {
            provider: "afdian".to_string(),
            external_id,
            label,
            action,
        });
    }

    // 3. Polar.sh: `{ "type": "subscription.created" | "order.paid" | ..., "data": { ... } }`
    if let Some(event_type) = payload.get("type").and_then(|v| v.as_str())
        && let Some(data) = payload.get("data")
    {
        let metadata = data.get("metadata");
        let external_id = value_as_non_empty_id(metadata.and_then(|m| m.get("external_id")))
            .or_else(|| value_as_non_empty_id(data.get("subscription_id")))
            .or_else(|| value_as_non_empty_id(data.get("id")))
            .or_else(|| value_as_non_empty_id(data.get("customer_id")))
            .ok_or_else(|| "polar payload missing external_id / data.id".to_string())?;
        let label = value_as_non_empty_id(data.get("customer").and_then(|c| c.get("email")))
            .or_else(|| value_as_non_empty_id(data.get("user").and_then(|u| u.get("email"))))
            .unwrap_or_else(|| "polar".to_string());
        let event_lower = event_type.trim().to_ascii_lowercase();
        let action = match event_lower.as_str() {
            "subscription.revoked"
            | "subscription.canceled"
            | "order.refunded"
            | "benefit_grant.revoked" => WebhookAction::Revoke,
            "subscription.created"
            | "subscription.active"
            | "subscription.uncanceled"
            | "order.paid"
            | "order.created"
            | "benefit_grant.created"
            | "benefit_grant.updated" => {
                let default_days = if data
                    .get("recurring_interval")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("year"))
                {
                    365
                } else {
                    30
                };
                let days = value_as_positive_days(metadata.and_then(|m| m.get("days")))
                    .unwrap_or(default_days);
                WebhookAction::IssueOrExtend { days }
            }
            "subscription.updated" => {
                let status = data
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    status.as_str(),
                    "canceled" | "revoked" | "incomplete_expired"
                ) {
                    WebhookAction::Revoke
                } else {
                    let days =
                        value_as_positive_days(metadata.and_then(|m| m.get("days"))).unwrap_or(30);
                    WebhookAction::IssueOrExtend { days }
                }
            }
            other => return Err(format!("unsupported polar event `{other}`")),
        };
        return Ok(SponsorWebhookEvent {
            provider: "polar".to_string(),
            external_id,
            label,
            action,
        });
    }

    // 4. Unified generic payload: `{ "provider"?, "event"|"action", "external_id", "days"?, "label"? }`
    if let Some(external_id) = value_as_non_empty_id(payload.get("external_id")) {
        let provider = value_as_non_empty_id(payload.get("provider"))
            .unwrap_or_else(|| "sponsor".to_string())
            .to_ascii_lowercase();
        let event_raw = payload
            .get("event")
            .or_else(|| payload.get("action"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| "generic webhook payload missing `event` or `action`".to_string())?
            .trim()
            .to_ascii_lowercase();
        let label = value_as_non_empty_id(payload.get("label")).unwrap_or_else(|| provider.clone());
        let action = match event_raw.as_str() {
            "issue" | "extend" | "renew" | "paid" | "active" => {
                let days = value_as_positive_days(payload.get("days")).unwrap_or(30);
                WebhookAction::IssueOrExtend { days }
            }
            "revoke" | "cancel" | "cancelled" | "refund" | "refunded" | "expired" => {
                WebhookAction::Revoke
            }
            other => return Err(format!("unsupported webhook event `{other}`")),
        };
        return Ok(SponsorWebhookEvent {
            provider,
            external_id,
            label,
            action,
        });
    }

    Err("unrecognized sponsor webhook payload".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitDecision {
    Allowed,
    Limited { retry_after_secs: u64 },
}

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

/// Bounded per-key token-bucket rate limiter (requests per minute).
pub struct RateLimiter {
    max_buckets: usize,
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_RATE_BUCKETS)
    }
}

impl RateLimiter {
    pub fn new(max_buckets: usize) -> Self {
        Self {
            max_buckets: max_buckets.max(1),
            buckets: Mutex::new(HashMap::new()),
        }
    }

    pub fn check_and_take(&self, bucket_key: &str, rpm: u32) -> RateLimitDecision {
        self.check_and_take_at(bucket_key, rpm, Instant::now())
    }

    pub fn check_and_take_at(&self, bucket_key: &str, rpm: u32, now: Instant) -> RateLimitDecision {
        if rpm == 0 {
            return RateLimitDecision::Allowed;
        }
        let capacity = f64::from(rpm);
        let refill_per_sec = capacity / 60.0;

        let mut map = self.buckets.lock();
        if let Some(bucket) = map.get_mut(bucket_key) {
            let elapsed = now
                .saturating_duration_since(bucket.last_refill)
                .as_secs_f64();
            bucket.tokens = (bucket.tokens + elapsed * refill_per_sec).min(capacity);
            bucket.last_refill = now;
            if bucket.tokens >= 1.0 {
                bucket.tokens -= 1.0;
                return RateLimitDecision::Allowed;
            }
            let wait_secs = ((1.0 - bucket.tokens) / refill_per_sec).ceil().max(1.0) as u64;
            return RateLimitDecision::Limited {
                retry_after_secs: wait_secs,
            };
        }

        if map.len() >= self.max_buckets {
            // Evict idle buckets (fully refilled after >= 60s), then oldest touched bucket.
            map.retain(|_, b| now.saturating_duration_since(b.last_refill).as_secs() < 60);
            if map.len() >= self.max_buckets
                && let Some(evict_key) = map
                    .iter()
                    .min_by_key(|(_, b)| b.last_refill)
                    .map(|(k, _)| k.clone())
            {
                map.remove(&evict_key);
            }
        }

        map.insert(
            bucket_key.to_string(),
            Bucket {
                tokens: (capacity - 1.0).max(0.0),
                last_refill: now,
            },
        );
        RateLimitDecision::Allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn rfc4231_hmac_sha256_test_vectors_match() {
        // RFC 4231 Test Case 1: key = 0x0b * 20, data = "Hi There"
        let mac1 = hmac_sha256(&[0x0bu8; 20], b"Hi There");
        assert_eq!(
            hex::encode(mac1),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let mac2 = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac2),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // RFC 4231 Test Case 6: key > block size (131 bytes of 0xaa)
        let mac6 = hmac_sha256(
            &[0xaau8; 131],
            b"Test Using Larger Than Block-Size Key - Hash Key First",
        );
        assert_eq!(
            hex::encode(mac6),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );

        assert!(constant_time_eq(b"secret", b"secret"));
        assert!(!constant_time_eq(b"secret", b"secrex"));
        assert!(!constant_time_eq(b"secret", b"short"));
    }

    #[tokio::test]
    async fn pro_key_issue_extend_preserves_key_and_handles_expiry_revocation_and_static_keys() {
        let cfg = ProKeyConfig {
            master_secret: "test-master-secret-value".to_string(),
            static_keys: vec!["dev-static-pro-key".to_string()],
            ..Default::default()
        };
        let svc = ProKeyService::new_memory(cfg.clone());

        let issued = svc
            .issue(Some("team_alpha"), "Alpha Team", 30)
            .await
            .expect("issue");
        assert!(issued.pro_key.starts_with("ck_pro_team_alpha_"));
        assert_eq!(issued.pro_key.len(), "ck_pro_team_alpha_".len() + 16);
        assert!(issued.signing_secret.starts_with("cks_"));
        assert_eq!(issued.signing_secret.len(), 4 + 64);
        assert_eq!(
            issued.signing_secret,
            derive_signing_secret(&cfg.master_secret, "team_alpha").unwrap()
        );

        assert_eq!(
            svc.authenticate(&issued.pro_key).await.unwrap(),
            AuthTier::Pro {
                key_id: "team_alpha".to_string()
            }
        );

        // Renewing / extending preserves the exact Pro Key string and signing secret.
        let extended = svc.extend("team_alpha", 60).await.expect("extend");
        assert!(extended.expires_at >= issued.expires_at + 60 * SECS_PER_DAY - 2);
        assert_eq!(
            format_pro_key(&cfg.master_secret, &extended.key_id),
            issued.pro_key
        );
        assert_eq!(
            svc.authenticate(&issued.pro_key).await.unwrap(),
            AuthTier::Pro {
                key_id: "team_alpha".to_string()
            }
        );

        //Tampered key fails MAC check.
        let mut tampered = issued.pro_key.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == '0' { '1' } else { '0' });
        assert!(matches!(
            svc.authenticate(&tampered).await,
            Err(ProKeyAuthError::Invalid(_))
        ));

        // Revocation fails authentication and inspection.
        svc.revoke("team_alpha").await.expect("revoke");
        assert!(matches!(
            svc.authenticate(&issued.pro_key).await,
            Err(ProKeyAuthError::Invalid(_))
        ));
        let inspected_revoked = svc.inspect_key(&issued.pro_key).await.unwrap();
        assert!(!inspected_revoked.valid);
        assert_eq!(inspected_revoked.status, "revoked");

        // Expired record returns ProKeyAuthError::Expired.
        let past_rec = ProKeyRecord {
            key_id: "expired_1".to_string(),
            expires_at: Timestamp::now().as_second() - 10,
            label: "old".to_string(),
            revoked: false,
            created_at: Timestamp::now().as_second() - 100,
        };
        svc.store.insert(&past_rec).await.unwrap();
        let expired_key = format_pro_key(&cfg.master_secret, "expired_1");
        assert_eq!(
            svc.authenticate(&expired_key).await,
            Err(ProKeyAuthError::Expired)
        );
        let inspected_expired = svc.inspect_key(&expired_key).await.unwrap();
        assert!(!inspected_expired.valid);
        assert_eq!(inspected_expired.status, "expired");

        // Static key works even when master_secret is empty.
        let static_only = ProKeyService::new_memory(ProKeyConfig {
            master_secret: String::new(),
            static_keys: vec!["dev-static-pro-key".to_string()],
            ..Default::default()
        });
        assert!(matches!(
            static_only.authenticate("dev-static-pro-key").await,
            Ok(AuthTier::Pro { .. })
        ));
        assert!(matches!(
            static_only.authenticate(&issued.pro_key).await,
            Err(ProKeyAuthError::Invalid(_))
        ));

        let sig_v1 = sign_url_hmac(
            "secret",
            r#"{"type":"bar"}"#,
            "png",
            2.0,
            true,
            1_900_000_000,
        );
        assert!(verify_signed_url_hmac(
            "secret",
            &sig_v1,
            r#"{"type":"bar"}"#,
            "png",
            2.0,
            true,
            1_900_000_000
        ));
        let sig_v2 = sign_url_hmac_with_wm(
            "secret",
            r#"{"type":"bar"}"#,
            "png",
            2.0,
            true,
            1_900_000_000,
            Some("Acme"),
        );
        assert!(verify_signed_url_hmac_with_wm(
            "secret",
            &sig_v2,
            r#"{"type":"bar"}"#,
            "png",
            2.0,
            true,
            1_900_000_000,
            Some("Acme"),
        ));
        assert!(!verify_signed_url_hmac_with_wm(
            "secret",
            &sig_v2,
            r#"{"type":"bar"}"#,
            "png",
            2.0,
            true,
            1_900_000_000,
            None,
        ));
    }

    #[test]
    fn webhook_signature_and_payload_parsers_support_all_providers() {
        let body = br#"{"meta":{"event_name":"subscription_created"}}"#;
        let secret = "whsec_123";
        let sig_hex = hex::encode(hmac_sha256(secret.as_bytes(), body));
        assert!(verify_webhook_signature(secret, &sig_hex, body));
        assert!(verify_webhook_signature(
            secret,
            &format!("sha256={sig_hex}"),
            body
        ));
        assert!(!verify_webhook_signature(secret, "deadbeef", body));
        assert!(!verify_webhook_signature("", &sig_hex, body));

        // LemonSqueezy
        let ls = json!({
            "meta": {
                "event_name": "subscription_payment_success",
                "custom_data": { "external_id": "sub_ls_42", "days": 30 }
            },
            "data": {
                "id": "inv_999",
                "attributes": { "subscription_id": 42, "user_email": "u@example.com" }
            }
        });
        let parsed_ls = parse_sponsor_webhook(&ls).unwrap();
        assert_eq!(parsed_ls.provider, "lemonsqueezy");
        assert_eq!(parsed_ls.external_id, "sub_ls_42");
        assert_eq!(parsed_ls.action, WebhookAction::IssueOrExtend { days: 30 });

        // Polar.sh
        let polar_cancel = json!({
            "type": "subscription.revoked",
            "data": { "id": "sub_polar_7", "customer": { "email": "p@example.com" } }
        });
        let parsed_polar = parse_sponsor_webhook(&polar_cancel).unwrap();
        assert_eq!(parsed_polar.provider, "polar");
        assert_eq!(parsed_polar.external_id, "sub_polar_7");
        assert_eq!(parsed_polar.action, WebhookAction::Revoke);

        // 爱发电 (Afdian)
        let afdian = json!({
            "ec": 200,
            "data": {
                "type": "order",
                "order": {
                    "out_trade_no": "20260101001",
                    "user_id": "afd_user_88",
                    "month": 2,
                    "status": 2
                }
            }
        });
        let parsed_afdian = parse_sponsor_webhook(&afdian).unwrap();
        assert_eq!(parsed_afdian.provider, "afdian");
        assert_eq!(parsed_afdian.external_id, "afd_user_88");
        assert_eq!(
            parsed_afdian.action,
            WebhookAction::IssueOrExtend { days: 60 }
        );
    }

    #[test]
    fn rate_limiter_enforces_rpm_bounds_and_zero_disable() {
        let limiter = RateLimiter::new(2);
        let t0 = Instant::now();

        // rpm=0 disables limiting
        for _ in 0..10 {
            assert_eq!(
                limiter.check_and_take_at("ip:1.1.1.1", 0, t0),
                RateLimitDecision::Allowed
            );
        }

        // rpm=2 allows 2 immediate requests, rejects 3rd with Retry-After >= 1
        assert_eq!(
            limiter.check_and_take_at("ip:10.0.0.1", 2, t0),
            RateLimitDecision::Allowed
        );
        assert_eq!(
            limiter.check_and_take_at("ip:10.0.0.1", 2, t0),
            RateLimitDecision::Allowed
        );
        assert!(matches!(
            limiter.check_and_take_at("ip:10.0.0.1", 2, t0),
            RateLimitDecision::Limited {
                retry_after_secs: 30
            }
        ));

        // After 30 seconds, 1 token has refilled
        assert_eq!(
            limiter.check_and_take_at("ip:10.0.0.1", 2, t0 + Duration::from_secs(30)),
            RateLimitDecision::Allowed
        );

        // Bounded max_buckets evicts oldest bucket cleanly
        assert_eq!(
            limiter.check_and_take_at("ip:10.0.0.2", 2, t0 + Duration::from_secs(1)),
            RateLimitDecision::Allowed
        );
        assert_eq!(
            limiter.check_and_take_at("ip:10.0.0.3", 2, t0 + Duration::from_secs(2)),
            RateLimitDecision::Allowed
        );
        assert_eq!(limiter.buckets.lock().len(), 2);
    }
}
