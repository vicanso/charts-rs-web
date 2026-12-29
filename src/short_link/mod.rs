use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::config::{
    DatabaseConfig, RedisConfig, ShortLinkConfig, must_new_database_config, must_new_redis_config,
    must_new_short_link_config,
};
use crate::error::{HttpError, HttpResult};
use crate::pro_key::AuthTier;

#[cfg(feature = "redis-store")]
pub mod redis_store;
#[cfg(any(feature = "postgres-store", feature = "mysql-store"))]
pub mod sqlx_store;

pub const NANOID_LENGTH: usize = 10;
pub const MIN_CUSTOM_ID_LEN: usize = 4;
pub const MAX_CUSTOM_ID_LEN: usize = 64;
pub const MAX_ID_ALLOCATION_ATTEMPTS: usize = 5;
const NANOID_ALPHABET: &[u8; 64] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_-";

pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Created { revision: u64 },
    Updated { revision: u64 },
    Forbidden,
}

/// Pluggable asynchronous storage abstraction for chart short links.
pub trait ShortLinkStore: Send + Sync {
    fn backend_name(&self) -> &'static str {
        "custom"
    }

    /// True for expiring stores (Memory/Redis), false for permanent SQL stores.
    fn supports_ttl(&self) -> bool {
        true
    }

    /// Atomically insert `record` if `id` does not currently exist (or in MemoryStore if expired).
    /// Returns `Ok(true)` if inserted, `Ok(false)` if `id` already exists (collision).
    fn insert<'a>(
        &'a self,
        id: &'a str,
        record: &'a ShortLinkRecord,
        ttl: Option<Duration>,
    ) -> StoreFuture<'a, Result<bool, String>>;

    /// Atomically create a fixed short link or update an active record owned by `owner_key_id`.
    fn upsert<'a>(
        &'a self,
        id: &'a str,
        record: &'a ShortLinkRecord,
        owner_key_id: &'a str,
        ttl: Option<Duration>,
    ) -> StoreFuture<'a, Result<UpsertOutcome, String>>;

    fn get<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>>;

    /// Retrieve a shared record handle, avoiding deep-cloning `options` on in-memory stores.
    fn get_arc<'a>(
        &'a self,
        id: &'a str,
    ) -> StoreFuture<'a, Result<Option<Arc<ShortLinkRecord>>, String>> {
        Box::pin(async move { Ok(self.get(id).await?.map(Arc::new)) })
    }

    /// Physically delete expired rows/entries when the backend retains expired records.
    fn purge_expired<'a>(&'a self) -> StoreFuture<'a, Result<u64, String>> {
        Box::pin(async move { Ok(0) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlDialect {
    Postgres,
    MySql,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortLinkBackendKind {
    Memory,
    Redis,
    Postgres,
    MySql,
}

impl From<SqlDialect> for ShortLinkBackendKind {
    fn from(dialect: SqlDialect) -> Self {
        match dialect {
            SqlDialect::Postgres => ShortLinkBackendKind::Postgres,
            SqlDialect::MySql => ShortLinkBackendKind::MySql,
        }
    }
}

pub fn detect_db_dialect(url: &str) -> Result<SqlDialect, String> {
    let normalized = url.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err("DATABASE_URL is empty".to_string());
    }
    if normalized.starts_with("postgres://") || normalized.starts_with("postgresql://") {
        return Ok(SqlDialect::Postgres);
    }
    if normalized.starts_with("mysql://") || normalized.starts_with("mariadb://") {
        return Ok(SqlDialect::MySql);
    }
    Err("unsupported DATABASE_URL scheme; expected postgres://, postgresql://, mysql://, or mariadb://".to_string())
}

pub fn resolve_backend_kind(
    short_cfg: &ShortLinkConfig,
    redis_cfg: &RedisConfig,
    db_cfg: &DatabaseConfig,
) -> Result<ShortLinkBackendKind, String> {
    let store = short_cfg.store.trim().to_ascii_lowercase();
    let has_redis = !redis_cfg.url.trim().is_empty();
    let has_db = !db_cfg.url.trim().is_empty();

    match store.as_str() {
        "" => match (has_redis, has_db) {
            (false, false) => Ok(ShortLinkBackendKind::Memory),
            (true, false) => Ok(ShortLinkBackendKind::Redis),
            (false, true) => detect_db_dialect(&db_cfg.url).map(ShortLinkBackendKind::from),
            (true, true) => Err(
                "both REDIS_URL and DATABASE_URL are configured; set SHORTLINK_STORE to 'redis', 'database', or 'memory' to select one"
                    .to_string(),
            ),
        },
        "memory" => Ok(ShortLinkBackendKind::Memory),
        "redis" => {
            if !has_redis {
                return Err("SHORTLINK_STORE=redis requires REDIS_URL to be set".to_string());
            }
            Ok(ShortLinkBackendKind::Redis)
        }
        "database" | "sql" | "sqlx" => {
            if !has_db {
                return Err(format!("SHORTLINK_STORE={store} requires DATABASE_URL to be set"));
            }
            detect_db_dialect(&db_cfg.url).map(ShortLinkBackendKind::from)
        }
        "postgres" | "postgresql" => {
            if !has_db {
                return Err(format!("SHORTLINK_STORE={store} requires DATABASE_URL to be set"));
            }
            match detect_db_dialect(&db_cfg.url)? {
                SqlDialect::Postgres => Ok(ShortLinkBackendKind::Postgres),
                SqlDialect::MySql => Err(
                    "SHORTLINK_STORE is set to postgres, but DATABASE_URL is a MySQL URL"
                        .to_string(),
                ),
            }
        }
        "mysql" | "mariadb" => {
            if !has_db {
                return Err(format!("SHORTLINK_STORE={store} requires DATABASE_URL to be set"));
            }
            match detect_db_dialect(&db_cfg.url)? {
                SqlDialect::MySql => Ok(ShortLinkBackendKind::MySql),
                SqlDialect::Postgres => Err(
                    "SHORTLINK_STORE is set to mysql, but DATABASE_URL is a PostgreSQL URL"
                        .to_string(),
                ),
            }
        }
        other => Err(format!(
            "unsupported SHORTLINK_STORE `{other}`; expected one of: memory, redis, database, postgres, mysql"
        )),
    }
}

struct MemoryEntry {
    record: Arc<ShortLinkRecord>,
    expires_at: Option<Instant>,
}

/// Bounded in-memory [`ShortLinkStore`] with lazy expiration and oldest-expiry eviction.
pub struct MemoryStore {
    max_entries: usize,
    entries: RwLock<HashMap<String, MemoryEntry>>,
}

impl MemoryStore {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: RwLock::new(HashMap::new()),
        }
    }
}

impl ShortLinkStore for MemoryStore {
    fn backend_name(&self) -> &'static str {
        "memory"
    }

    fn supports_ttl(&self) -> bool {
        true
    }

    fn insert<'a>(
        &'a self,
        id: &'a str,
        record: &'a ShortLinkRecord,
        ttl: Option<Duration>,
    ) -> StoreFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let mut map = self
                .entries
                .write()
                .map_err(|_| "memory store lock poisoned".to_string())?;
            let now = Instant::now();

            if let Some(existing) = map.get(id) {
                if existing.expires_at.is_none_or(|exp| exp > now) {
                    return Ok(false);
                }
                map.remove(id);
            }

            if ttl.is_some_and(|d| d.is_zero()) {
                return Ok(true);
            }

            if map.len() >= self.max_entries {
                map.retain(|_, entry| entry.expires_at.is_none_or(|exp| exp > now));
                if map.len() >= self.max_entries
                    && let Some(evict_key) = map
                        .iter()
                        .min_by_key(|(_, entry)| (entry.expires_at.is_none(), entry.expires_at))
                        .map(|(k, _)| k.clone())
                {
                    map.remove(&evict_key);
                }
            }

            let expires_at = ttl.map(|d| now.checked_add(d).unwrap_or(now));
            map.insert(
                id.to_string(),
                MemoryEntry {
                    record: Arc::new(record.clone()),
                    expires_at,
                },
            );
            Ok(true)
        })
    }

    fn upsert<'a>(
        &'a self,
        id: &'a str,
        record: &'a ShortLinkRecord,
        owner_key_id: &'a str,
        ttl: Option<Duration>,
    ) -> StoreFuture<'a, Result<UpsertOutcome, String>> {
        Box::pin(async move {
            let mut map = self
                .entries
                .write()
                .map_err(|_| "memory store lock poisoned".to_string())?;
            let now = Instant::now();
            let now_secs = Timestamp::now().as_second();

            let active_owner_match = if let Some(existing) = map.get(id) {
                let is_active = existing.expires_at.is_none_or(|exp| exp > now)
                    && existing.record.expires_at.is_none_or(|exp| exp > now_secs);
                if is_active {
                    let owner_ok = existing
                        .record
                        .owner_key_id
                        .as_deref()
                        .is_some_and(|owner| {
                            crate::pro_key::constant_time_eq(
                                owner.as_bytes(),
                                owner_key_id.as_bytes(),
                            )
                        });
                    if !owner_ok {
                        return Ok(UpsertOutcome::Forbidden);
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };

            let expires_at = ttl.map(|d| now.checked_add(d).unwrap_or(now));
            if active_owner_match {
                let entry = map.get_mut(id).expect("checked active entry");
                let revision = entry.record.revision.saturating_add(1).max(2);
                let mut updated = record.clone();
                updated.revision = revision;
                updated.is_fixed = true;
                updated.owner_key_id = Some(owner_key_id.to_string());
                *entry = MemoryEntry {
                    record: Arc::new(updated),
                    expires_at,
                };
                return Ok(UpsertOutcome::Updated { revision });
            }

            map.remove(id);
            if map.len() >= self.max_entries {
                map.retain(|_, entry| {
                    entry.expires_at.is_none_or(|exp| exp > now)
                        && entry.record.expires_at.is_none_or(|exp| exp > now_secs)
                });
                if map.len() >= self.max_entries
                    && let Some(evict_key) = map
                        .iter()
                        .min_by_key(|(_, entry)| (entry.expires_at.is_none(), entry.expires_at))
                        .map(|(k, _)| k.clone())
                {
                    map.remove(&evict_key);
                }
            }

            let mut created = record.clone();
            created.revision = 1;
            created.is_fixed = true;
            created.owner_key_id = Some(owner_key_id.to_string());
            map.insert(
                id.to_string(),
                MemoryEntry {
                    record: Arc::new(created),
                    expires_at,
                },
            );
            Ok(UpsertOutcome::Created { revision: 1 })
        })
    }

    fn get<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
        Box::pin(async move { Ok(self.get_arc(id).await?.map(|arc| (*arc).clone())) })
    }

    fn get_arc<'a>(
        &'a self,
        id: &'a str,
    ) -> StoreFuture<'a, Result<Option<Arc<ShortLinkRecord>>, String>> {
        Box::pin(async move {
            let now = Instant::now();
            let expired = {
                let map = self
                    .entries
                    .read()
                    .map_err(|_| "memory store lock poisoned".to_string())?;
                match map.get(id) {
                    Some(entry) if entry.expires_at.is_none_or(|exp| exp > now) => {
                        return Ok(Some(entry.record.clone()));
                    }
                    Some(_) => true,
                    None => false,
                }
            };
            if expired {
                let mut map = self
                    .entries
                    .write()
                    .map_err(|_| "memory store lock poisoned".to_string())?;
                if map
                    .get(id)
                    .is_some_and(|entry| entry.expires_at.is_some_and(|exp| exp <= now))
                {
                    map.remove(id);
                }
            }
            Ok(None)
        })
    }

    fn purge_expired<'a>(&'a self) -> StoreFuture<'a, Result<u64, String>> {
        Box::pin(async move {
            let mut map = self
                .entries
                .write()
                .map_err(|_| "memory store lock poisoned".to_string())?;
            let now = Instant::now();
            let now_secs = Timestamp::now().as_second();
            let before = map.len();
            map.retain(|_, entry| {
                entry.expires_at.is_none_or(|exp| exp > now)
                    && entry.record.expires_at.is_none_or(|exp| exp > now_secs)
            });
            Ok((before - map.len()) as u64)
        })
    }
}

pub fn generate_nanoid(len: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| format!("failed to generate short-link id: {e}"))?;
    let mut out = String::with_capacity(len);
    for b in bytes {
        out.push(NANOID_ALPHABET[(b & 0x3f) as usize] as char);
    }
    Ok(out)
}

pub fn is_valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.as_bytes().iter().all(|b| NANOID_ALPHABET.contains(b))
}

pub fn is_valid_custom_id(id: &str) -> bool {
    (MIN_CUSTOM_ID_LEN..=MAX_CUSTOM_ID_LEN).contains(&id.len())
        && id.as_bytes().iter().all(|b| NANOID_ALPHABET.contains(b))
}

fn default_expose_meta() -> bool {
    true
}

fn default_revision() -> u64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShortLinkRecord {
    // Keep `revision` first so serialized JSON always starts with `{"revision":1,...}` for Redis Lua.
    #[serde(default = "default_revision")]
    pub revision: u64,
    pub format: String,
    pub scale: f32,
    pub options: Value,
    pub created_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
    #[serde(default)]
    pub watermarked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watermark_text: Option<String>,
    #[serde(default)]
    pub owner_key_id: Option<String>,
    #[serde(default = "default_expose_meta")]
    pub expose_meta: bool,
    #[serde(default)]
    pub require_read_sig: bool,
    #[serde(default)]
    pub is_fixed: bool,
}

impl Default for ShortLinkRecord {
    fn default() -> Self {
        Self {
            revision: 1,
            format: "svg".to_string(),
            scale: 1.0,
            options: Value::Null,
            created_at: 0,
            expires_at: None,
            watermarked: false,
            watermark_text: None,
            owner_key_id: None,
            expose_meta: true,
            require_read_sig: false,
            is_fixed: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CreateShortLinkOptions {
    pub ttl: Option<u64>,
    pub tier: AuthTier,
    pub watermarked: bool,
    pub watermark_text: Option<String>,
    pub expose_meta: Option<bool>,
    pub require_read_sig: bool,
}

impl CreateShortLinkOptions {
    fn owner_key_id(&self) -> Option<String> {
        match &self.tier {
            AuthTier::Pro { key_id } => Some(key_id.clone()),
            AuthTier::Free => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CreatedShortLink {
    pub id: String,
    pub path: String,
    pub format: String,
    pub scale: f32,
    pub ttl: Option<u64>,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub watermarked: bool,
    pub watermark_text: Option<String>,
    pub expose_meta: bool,
    pub require_read_sig: bool,
    pub revision: u64,
    pub is_fixed: bool,
    pub updated: Option<bool>,
}

pub struct ShortLinkService {
    store: Arc<dyn ShortLinkStore>,
    config: ShortLinkConfig,
}

impl ShortLinkService {
    pub fn new(store: Arc<dyn ShortLinkStore>, config: ShortLinkConfig) -> Self {
        Self { store, config }
    }

    pub async fn from_env_config() -> Result<Self, String> {
        let short_cfg = must_new_short_link_config();
        let redis_cfg = must_new_redis_config();
        let db_cfg = must_new_database_config();

        let kind = resolve_backend_kind(&short_cfg, &redis_cfg, &db_cfg)?;
        let store: Arc<dyn ShortLinkStore> = match kind {
            ShortLinkBackendKind::Memory => Arc::new(MemoryStore::new(short_cfg.max_entries)),
            ShortLinkBackendKind::Redis => {
                #[cfg(feature = "redis-store")]
                {
                    Arc::new(redis_store::RedisStore::connect(&redis_cfg).await?)
                }
                #[cfg(not(feature = "redis-store"))]
                {
                    return Err(
                        "Redis store requested, but binary was compiled without the `redis-store` feature"
                            .to_string(),
                    );
                }
            }
            ShortLinkBackendKind::Postgres => {
                #[cfg(feature = "postgres-store")]
                {
                    Arc::new(sqlx_store::SqlxStore::connect(SqlDialect::Postgres, &db_cfg).await?)
                }
                #[cfg(not(feature = "postgres-store"))]
                {
                    return Err(
                        "PostgreSQL store requested, but binary was compiled without the `postgres-store` feature"
                            .to_string(),
                    );
                }
            }
            ShortLinkBackendKind::MySql => {
                #[cfg(feature = "mysql-store")]
                {
                    Arc::new(sqlx_store::SqlxStore::connect(SqlDialect::MySql, &db_cfg).await?)
                }
                #[cfg(not(feature = "mysql-store"))]
                {
                    return Err(
                        "MySQL store requested, but binary was compiled without the `mysql-store` feature"
                            .to_string(),
                    );
                }
            }
        };

        Ok(Self::new(store, short_cfg))
    }

    pub fn backend_name(&self) -> &'static str {
        self.store.backend_name()
    }

    pub fn base_url(&self) -> &str {
        &self.config.base_url
    }

    pub fn resolve_ttl_for_tier(&self, tier: &AuthTier, ttl_secs: Option<u64>) -> HttpResult<u64> {
        if matches!(ttl_secs, Some(0)) {
            return Err(HttpError {
                message: "ttl must be greater than 0 seconds".to_string(),
                category: "short_link".to_string(),
                code: "invalid_ttl".to_string(),
                ..Default::default()
            });
        }
        let effective = match tier {
            AuthTier::Pro { .. } => {
                let max_ttl = self.config.pro_max_ttl.max(1);
                let default_ttl = self.config.pro_default_ttl.min(max_ttl).max(1);
                ttl_secs.unwrap_or(default_ttl).min(max_ttl)
            }
            AuthTier::Free => {
                let max_ttl = self.config.free_max_ttl.max(1);
                let default_ttl = self.config.default_ttl.min(max_ttl).max(1);
                ttl_secs.unwrap_or(default_ttl).min(max_ttl)
            }
        };
        Ok(effective)
    }

    #[cfg(test)]
    pub async fn create(
        &self,
        format: &str,
        scale: f32,
        options: Value,
        ttl_secs: Option<u64>,
    ) -> HttpResult<CreatedShortLink> {
        self.create_with_options(
            format,
            scale,
            options,
            CreateShortLinkOptions {
                ttl: ttl_secs,
                ..Default::default()
            },
        )
        .await
    }

    pub async fn create_with_options(
        &self,
        format: &str,
        scale: f32,
        options: Value,
        opts: CreateShortLinkOptions,
    ) -> HttpResult<CreatedShortLink> {
        let effective_ttl = self.resolve_ttl_for_tier(&opts.tier, opts.ttl)?;
        let created_at = Timestamp::now().as_second();
        let expires_at =
            created_at.saturating_add(i64::try_from(effective_ttl).unwrap_or(i64::MAX / 2));
        let owner_key_id = opts.owner_key_id();
        let expose_meta = opts.expose_meta.unwrap_or(!opts.tier.is_pro());
        let watermarked = opts.watermarked || opts.watermark_text.is_some();
        let record = ShortLinkRecord {
            revision: 1,
            format: format.to_string(),
            scale,
            options,
            created_at,
            expires_at: Some(expires_at),
            watermarked,
            watermark_text: opts.watermark_text,
            owner_key_id,
            expose_meta,
            require_read_sig: opts.require_read_sig,
            is_fixed: false,
        };
        let store_ttl = if self.store.supports_ttl() {
            Some(Duration::from_secs(effective_ttl))
        } else {
            None
        };

        let mut id = String::new();
        for _ in 0..MAX_ID_ALLOCATION_ATTEMPTS {
            let candidate = generate_nanoid(NANOID_LENGTH)
                .map_err(|msg| HttpError::new_with_category(&msg, "short_link"))?;
            let inserted = self
                .store
                .insert(&candidate, &record, store_ttl)
                .await
                .map_err(|msg| HttpError::new_with_category(&msg, "short_link"))?;
            if inserted {
                id = candidate;
                break;
            }
        }
        if id.is_empty() {
            return Err(HttpError::new_with_category_status(
                "failed to allocate unique short-link id",
                "short_link",
                500,
            ));
        }

        Ok(CreatedShortLink {
            path: format!("/s/{id}"),
            id,
            format: format.to_string(),
            scale,
            ttl: Some(effective_ttl),
            created_at,
            expires_at: Some(expires_at),
            watermarked: record.watermarked,
            watermark_text: record.watermark_text,
            expose_meta: record.expose_meta,
            require_read_sig: record.require_read_sig,
            revision: 1,
            is_fixed: false,
            updated: None,
        })
    }

    pub async fn upsert_with_options(
        &self,
        raw_id: &str,
        format: &str,
        scale: f32,
        options: Value,
        opts: CreateShortLinkOptions,
    ) -> HttpResult<CreatedShortLink> {
        let AuthTier::Pro { key_id } = &opts.tier else {
            return Err(HttpError {
                message: "valid Pro Key required to create or update fixed short links".to_string(),
                category: "auth".to_string(),
                code: "pro_key_required".to_string(),
                status: 401,
                extra: None,
            });
        };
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
        let effective_ttl = self.resolve_ttl_for_tier(&opts.tier, opts.ttl)?;
        let created_at = Timestamp::now().as_second();
        let expires_at =
            created_at.saturating_add(i64::try_from(effective_ttl).unwrap_or(i64::MAX / 2));
        let expose_meta = opts.expose_meta.unwrap_or(false);
        let watermarked = opts.watermarked || opts.watermark_text.is_some();
        let record = ShortLinkRecord {
            revision: 1,
            format: format.to_string(),
            scale,
            options,
            created_at,
            expires_at: Some(expires_at),
            watermarked,
            watermark_text: opts.watermark_text,
            owner_key_id: Some(key_id.clone()),
            expose_meta,
            require_read_sig: opts.require_read_sig,
            is_fixed: true,
        };
        let store_ttl = if self.store.supports_ttl() {
            Some(Duration::from_secs(effective_ttl))
        } else {
            None
        };

        let outcome = self
            .store
            .upsert(id, &record, key_id, store_ttl)
            .await
            .map_err(|msg| HttpError::new_with_category(&msg, "short_link"))?;

        let (revision, updated) = match outcome {
            UpsertOutcome::Forbidden => {
                return Err(HttpError {
                    message: "short link is owned by another key or cannot be overwritten"
                        .to_string(),
                    category: "short_link".to_string(),
                    code: "short_link_forbidden".to_string(),
                    status: 403,
                    extra: None,
                });
            }
            UpsertOutcome::Created { revision } => (revision, false),
            UpsertOutcome::Updated { revision } => (revision, true),
        };

        Ok(CreatedShortLink {
            path: format!("/s/{id}"),
            id: id.to_string(),
            format: format.to_string(),
            scale,
            ttl: Some(effective_ttl),
            created_at,
            expires_at: Some(expires_at),
            watermarked: record.watermarked,
            watermark_text: record.watermark_text,
            expose_meta: record.expose_meta,
            require_read_sig: record.require_read_sig,
            revision,
            is_fixed: true,
            updated: Some(updated),
        })
    }

    pub async fn purge_expired(&self) -> Result<u64, String> {
        self.store.purge_expired().await
    }

    pub fn spawn_cleanup_task(self: &Arc<Self>, interval: Duration) -> tokio::task::JoinHandle<()> {
        let svc = Arc::clone(self);
        let period = interval.max(Duration::from_secs(1));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(period);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match svc.purge_expired().await {
                    Ok(removed) if removed > 0 => {
                        tracing::info!(removed, "purged expired short links");
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, "short-link expiry cleanup failed");
                    }
                }
            }
        })
    }

    pub async fn get(&self, id: &str) -> HttpResult<Option<ShortLinkRecord>> {
        if !is_valid_id(id) {
            return Ok(None);
        }
        let Some(record) = self
            .store
            .get(id)
            .await
            .map_err(|msg| HttpError::new_with_category(&msg, "short_link"))?
        else {
            return Ok(None);
        };
        if let Some(expires_at) = record.expires_at
            && Timestamp::now().as_second() >= expires_at
        {
            return Ok(None);
        }
        Ok(Some(record))
    }

    pub async fn get_arc(&self, id: &str) -> HttpResult<Option<Arc<ShortLinkRecord>>> {
        if !is_valid_id(id) {
            return Ok(None);
        }
        let Some(record) = self
            .store
            .get_arc(id)
            .await
            .map_err(|msg| HttpError::new_with_category(&msg, "short_link"))?
        else {
            return Ok(None);
        };
        if let Some(expires_at) = record.expires_at
            && Timestamp::now().as_second() >= expires_at
        {
            return Ok(None);
        }
        Ok(Some(record))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn sample_record(format: &str, expires_at: Option<i64>) -> ShortLinkRecord {
        ShortLinkRecord {
            format: format.to_string(),
            scale: 1.0,
            options: json!({"type": "bar"}),
            created_at: Timestamp::now().as_second(),
            expires_at,
            ..Default::default()
        }
    }

    #[test]
    fn nanoid_is_url_safe_and_expected_length() {
        let id = generate_nanoid(NANOID_LENGTH).expect("nanoid");
        assert_eq!(id.len(), NANOID_LENGTH);
        assert!(is_valid_id(&id));
        assert!(!is_valid_id("bad/id"));
        assert!(!is_valid_id(""));
    }

    #[test]
    fn resolve_backend_kind_handles_explicit_auto_and_errors() {
        let base_short = ShortLinkConfig::default();
        let empty_redis = RedisConfig::default();
        let empty_db = DatabaseConfig::default();
        let some_redis = RedisConfig {
            url: "redis://127.0.0.1:6379/0".to_string(),
            ..Default::default()
        };
        let pg_db = DatabaseConfig {
            url: "postgres://user:pass@localhost:5432/charts".to_string(),
            ..Default::default()
        };
        let mysql_db = DatabaseConfig {
            url: "mysql://user:pass@localhost:3306/charts".to_string(),
            ..Default::default()
        };

        assert_eq!(
            resolve_backend_kind(&base_short, &empty_redis, &empty_db).unwrap(),
            ShortLinkBackendKind::Memory
        );
        assert_eq!(
            resolve_backend_kind(&base_short, &some_redis, &empty_db).unwrap(),
            ShortLinkBackendKind::Redis
        );
        assert_eq!(
            resolve_backend_kind(&base_short, &empty_redis, &pg_db).unwrap(),
            ShortLinkBackendKind::Postgres
        );
        assert_eq!(
            resolve_backend_kind(&base_short, &empty_redis, &mysql_db).unwrap(),
            ShortLinkBackendKind::MySql
        );

        // Dual URL ambiguity when store is empty fails clearly.
        let dual_err = resolve_backend_kind(&base_short, &some_redis, &pg_db).unwrap_err();
        assert!(dual_err.contains("SHORTLINK_STORE"));

        // Explicit selection resolves dual URL configuration.
        let explicit_redis = ShortLinkConfig {
            store: "redis".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_backend_kind(&explicit_redis, &some_redis, &pg_db).unwrap(),
            ShortLinkBackendKind::Redis
        );

        let explicit_db = ShortLinkConfig {
            store: "database".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_backend_kind(&explicit_db, &some_redis, &mysql_db).unwrap(),
            ShortLinkBackendKind::MySql
        );

        let explicit_pg = ShortLinkConfig {
            store: "postgres".to_string(),
            ..Default::default()
        };
        assert_eq!(
            resolve_backend_kind(&explicit_pg, &empty_redis, &pg_db).unwrap(),
            ShortLinkBackendKind::Postgres
        );
        assert!(
            resolve_backend_kind(&explicit_pg, &empty_redis, &mysql_db)
                .unwrap_err()
                .contains("MySQL")
        );

        let explicit_mysql = ShortLinkConfig {
            store: "mysql".to_string(),
            ..Default::default()
        };
        assert!(
            resolve_backend_kind(&explicit_mysql, &empty_redis, &pg_db)
                .unwrap_err()
                .contains("PostgreSQL")
        );

        let missing_redis = ShortLinkConfig {
            store: "redis".to_string(),
            ..Default::default()
        };
        assert!(
            resolve_backend_kind(&missing_redis, &empty_redis, &empty_db)
                .unwrap_err()
                .contains("REDIS_URL")
        );

        let missing_db = ShortLinkConfig {
            store: "database".to_string(),
            ..Default::default()
        };
        assert!(
            resolve_backend_kind(&missing_db, &empty_redis, &empty_db)
                .unwrap_err()
                .contains("DATABASE_URL")
        );

        let bad_store = ShortLinkConfig {
            store: "sqlite".to_string(),
            ..Default::default()
        };
        assert!(
            resolve_backend_kind(&bad_store, &empty_redis, &empty_db)
                .unwrap_err()
                .contains("unsupported SHORTLINK_STORE")
        );
    }

    #[tokio::test]
    async fn memory_store_handles_ttl_collision_and_max_entries_eviction() {
        let store = MemoryStore::new(2);
        let r1 = sample_record("svg", None);
        let r2 = sample_record("png", None);
        let r3 = sample_record("webp", None);

        assert!(
            store
                .insert("k1", &r1, Some(Duration::from_millis(40)))
                .await
                .expect("insert k1")
        );
        // Active key cannot be overwritten via insert.
        assert!(
            !store
                .insert("k1", &r2, Some(Duration::from_secs(60)))
                .await
                .expect("collision k1")
        );
        assert_eq!(store.get("k1").await.unwrap().unwrap().format, "svg");

        assert!(
            store
                .insert("k2", &r2, Some(Duration::from_secs(60)))
                .await
                .expect("insert k2")
        );

        // Third distinct key forces eviction of k1 (earliest expiration).
        assert!(
            store
                .insert("k3", &r3, Some(Duration::from_secs(60)))
                .await
                .expect("insert k3")
        );
        assert!(store.get("k1").await.unwrap().is_none());
        assert_eq!(store.get("k2").await.unwrap().unwrap().format, "png");
        assert_eq!(store.get("k3").await.unwrap().unwrap().format, "webp");

        // Short TTL entry expires lazily and allows re-insertion under the same key.
        let expiring = MemoryStore::new(4);
        assert!(
            expiring
                .insert("short", &r1, Some(Duration::from_millis(20)))
                .await
                .expect("insert short")
        );
        tokio::time::sleep(Duration::from_millis(35)).await;
        assert!(expiring.get("short").await.unwrap().is_none());
        assert!(
            expiring
                .insert("short", &r2, Some(Duration::from_secs(60)))
                .await
                .expect("re-insert expired key")
        );
    }

    #[tokio::test]
    async fn short_link_service_validates_ttl_and_roundtrips_with_custom_store() {
        let store: Arc<dyn ShortLinkStore> = Arc::new(MemoryStore::new(16));
        let cfg = ShortLinkConfig {
            store: String::new(),
            default_ttl: 120,
            max_ttl: 300,
            free_max_ttl: 300,
            pro_default_ttl: 1_000,
            pro_max_ttl: 2_000,
            max_entries: 16,
            base_url: "https://charts.example.com".to_string(),
        };
        let svc = ShortLinkService::new(store, cfg);

        let zero_err = svc
            .create("png", 2.0, json!({"type": "bar"}), Some(0))
            .await
            .unwrap_err();
        assert_eq!(zero_err.code, "invalid_ttl");

        // Free tier clamps requested TTL at free_max_ttl (300s).
        let free_clamped = svc
            .create("png", 2.0, json!({"type": "bar"}), Some(999))
            .await
            .unwrap();
        assert_eq!(free_clamped.ttl, Some(300));
        assert!(free_clamped.expose_meta);

        // Pro tier defaults to pro_default_ttl and clamps at pro_max_ttl.
        let pro_default = svc
            .create_with_options(
                "svg",
                1.0,
                json!({"type": "bar"}),
                CreateShortLinkOptions {
                    tier: AuthTier::Pro {
                        key_id: "pk_1".to_string(),
                    },
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(pro_default.ttl, Some(1_000));
        assert!(!pro_default.expose_meta);

        let pro_clamped = svc
            .create_with_options(
                "svg",
                1.0,
                json!({"type": "bar"}),
                CreateShortLinkOptions {
                    ttl: Some(9_999),
                    tier: AuthTier::Pro {
                        key_id: "pk_1".to_string(),
                    },
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(pro_clamped.ttl, Some(2_000));

        let created = svc
            .create("png", 2.0, json!({"type": "bar", "theme": "ant"}), None)
            .await
            .expect("create default ttl");
        assert_eq!(created.ttl, Some(120));
        assert!(created.expires_at.is_some());
        assert_eq!(created.path, format!("/s/{}", created.id));

        let loaded = svc.get(&created.id).await.expect("get").expect("present");
        assert_eq!(loaded.format, "png");
        assert_eq!(loaded.scale, 2.0);
        assert_eq!(loaded.options["theme"], "ant");
        assert!(svc.get("../etc/passwd").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn legacy_short_link_json_defaults_and_purge_expired() {
        // Legacy pre-F4 JSON omits watermarked/owner_key_id/expose_meta/require_read_sig.
        let legacy_json = r#"{
            "format": "svg",
            "scale": 1.0,
            "options": {"type": "bar"},
            "created_at": 1700000000,
            "expires_at": 1700086400
        }"#;
        let rec: ShortLinkRecord = serde_json::from_str(legacy_json).unwrap();
        assert!(rec.expose_meta);
        assert!(!rec.watermarked);
        assert!(!rec.require_read_sig);
        assert!(rec.owner_key_id.is_none());
        assert_eq!(rec.expires_at, Some(1_700_086_400));

        let mem = Arc::new(MemoryStore::new(16));
        let past_rec = sample_record("svg", Some(Timestamp::now().as_second() - 30));
        let active_rec = sample_record("png", Some(Timestamp::now().as_second() + 300));
        mem.insert("expired_id", &past_rec, Some(Duration::from_secs(60)))
            .await
            .unwrap();
        mem.insert("active_id1", &active_rec, Some(Duration::from_secs(300)))
            .await
            .unwrap();
        let svc = ShortLinkService::new(mem.clone(), ShortLinkConfig::default());
        assert_eq!(svc.purge_expired().await.unwrap(), 1);
        assert!(mem.get("expired_id").await.unwrap().is_none());
        assert!(mem.get("active_id1").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn short_link_service_retries_collisions_up_to_five_attempts() {
        struct CollidingStore {
            reject_first: usize,
            attempts: AtomicUsize,
            inner: MemoryStore,
        }

        impl ShortLinkStore for CollidingStore {
            fn insert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<bool, String>> {
                Box::pin(async move {
                    let idx = self.attempts.fetch_add(1, Ordering::SeqCst);
                    if idx < self.reject_first {
                        return Ok(false);
                    }
                    self.inner.insert(id, record, ttl).await
                })
            }

            fn get<'a>(
                &'a self,
                id: &'a str,
            ) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
                self.inner.get(id)
            }

            fn upsert<'a>(
                &'a self,
                id: &'a str,
                record: &'a ShortLinkRecord,
                owner_key_id: &'a str,
                ttl: Option<Duration>,
            ) -> StoreFuture<'a, Result<UpsertOutcome, String>> {
                self.inner.upsert(id, record, owner_key_id, ttl)
            }
        }

        let cfg = ShortLinkConfig {
            store: String::new(),
            default_ttl: 120,
            max_ttl: 300,
            max_entries: 16,
            base_url: String::new(),
            ..Default::default()
        };

        let store_succeeds = Arc::new(CollidingStore {
            reject_first: 2,
            attempts: AtomicUsize::new(0),
            inner: MemoryStore::new(16),
        });
        let svc_ok = ShortLinkService::new(store_succeeds.clone(), cfg.clone());
        let created = svc_ok
            .create("svg", 1.0, json!({"type": "bar"}), None)
            .await
            .expect("succeeds on 3rd attempt");
        assert_eq!(store_succeeds.attempts.load(Ordering::SeqCst), 3);
        assert!(svc_ok.get(&created.id).await.unwrap().is_some());

        let store_exhausted = Arc::new(CollidingStore {
            reject_first: MAX_ID_ALLOCATION_ATTEMPTS,
            attempts: AtomicUsize::new(0),
            inner: MemoryStore::new(16),
        });
        let svc_fail = ShortLinkService::new(store_exhausted.clone(), cfg);
        let err = svc_fail
            .create("svg", 1.0, json!({"type": "bar"}), None)
            .await
            .unwrap_err();
        assert_eq!(err.status, 500);
        assert!(
            err.message
                .contains("failed to allocate unique short-link id")
        );
        assert_eq!(
            store_exhausted.attempts.load(Ordering::SeqCst),
            MAX_ID_ALLOCATION_ATTEMPTS
        );
    }
}
