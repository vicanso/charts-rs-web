use jiff::Timestamp;
use serde_json::Value;
use std::time::Duration;
use time::OffsetDateTime;
#[cfg(feature = "mysql-store")]
use time::PrimitiveDateTime;

use crate::config::DatabaseConfig;
use crate::short_link::{ShortLinkRecord, ShortLinkStore, SqlDialect, StoreFuture, UpsertOutcome};

use sqlx::AssertSqlSafe;
#[cfg(feature = "mysql-store")]
use sqlx::MySqlPool;
#[cfg(feature = "postgres-store")]
use sqlx::PgPool;
#[cfg(feature = "mysql-store")]
use sqlx::mysql::MySqlPoolOptions;
#[cfg(feature = "postgres-store")]
use sqlx::postgres::PgPoolOptions;
use sqlx::types::Json;

pub(crate) fn validate_sql_identifier(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 64 {
        return Err(format!(
            "invalid database tableName `{name}`: length must be 1..=64"
        ));
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("database tableName cannot be empty".to_string());
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Err(format!(
            "invalid database tableName `{name}`: must start with an ASCII letter or '_'"
        ));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "invalid database tableName `{name}`: only ASCII letters, digits, and '_' are allowed"
        ));
    }
    Ok(())
}

#[allow(dead_code)]
pub(crate) fn postgres_create_table_sql(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (
            id BIGSERIAL PRIMARY KEY,
            short_id VARCHAR(64) NOT NULL UNIQUE,
            format VARCHAR(16) NOT NULL,
            scale REAL NOT NULL,
            options JSONB NOT NULL,
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
            expires_at TIMESTAMPTZ NULL,
            watermarked BOOLEAN NOT NULL DEFAULT FALSE,
            watermark_text VARCHAR(128) NULL,
            owner_key_id VARCHAR(128) NULL,
            expose_meta BOOLEAN NOT NULL DEFAULT TRUE,
            require_read_sig BOOLEAN NOT NULL DEFAULT FALSE,
            revision BIGINT NOT NULL DEFAULT 1,
            is_fixed BOOLEAN NOT NULL DEFAULT FALSE
        )"
    )
}

#[allow(dead_code)]
pub(crate) fn postgres_alter_column_sqls(table: &str) -> Vec<String> {
    vec![
        format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS expires_at TIMESTAMPTZ NULL"),
        format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS watermarked BOOLEAN NOT NULL DEFAULT FALSE"
        ),
        format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS watermark_text VARCHAR(128) NULL"),
        format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS owner_key_id VARCHAR(128) NULL"),
        format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS expose_meta BOOLEAN NOT NULL DEFAULT TRUE"
        ),
        format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS require_read_sig BOOLEAN NOT NULL DEFAULT FALSE"
        ),
        format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS revision BIGINT NOT NULL DEFAULT 1"),
        format!(
            "ALTER TABLE {table} ADD COLUMN IF NOT EXISTS is_fixed BOOLEAN NOT NULL DEFAULT FALSE"
        ),
        format!("CREATE INDEX IF NOT EXISTS idx_{table}_expires_at ON {table} (expires_at)"),
    ]
}

#[allow(dead_code)]
pub(crate) fn mysql_create_table_sql(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{table}` (
            `id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
            `short_id` VARCHAR(64) NOT NULL,
            `format` VARCHAR(16) NOT NULL,
            `scale` FLOAT NOT NULL,
            `options` JSON NOT NULL,
            `created_at` DATETIME NOT NULL,
            `expires_at` DATETIME NULL,
            `watermarked` BOOLEAN NOT NULL DEFAULT FALSE,
            `watermark_text` VARCHAR(128) NULL,
            `owner_key_id` VARCHAR(128) NULL,
            `expose_meta` BOOLEAN NOT NULL DEFAULT TRUE,
            `require_read_sig` BOOLEAN NOT NULL DEFAULT FALSE,
            `revision` BIGINT UNSIGNED NOT NULL DEFAULT 1,
            `is_fixed` BOOLEAN NOT NULL DEFAULT FALSE,
            UNIQUE KEY `uk_short_id` (`short_id`),
            KEY `idx_expires_at` (`expires_at`)
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"
    )
}

#[allow(dead_code)]
pub(crate) fn mysql_alter_column_specs(table: &str) -> Vec<(&'static str, String)> {
    vec![
        (
            "expires_at",
            format!("ALTER TABLE `{table}` ADD COLUMN `expires_at` DATETIME NULL"),
        ),
        (
            "watermarked",
            format!(
                "ALTER TABLE `{table}` ADD COLUMN `watermarked` BOOLEAN NOT NULL DEFAULT FALSE"
            ),
        ),
        (
            "watermark_text",
            format!("ALTER TABLE `{table}` ADD COLUMN `watermark_text` VARCHAR(128) NULL"),
        ),
        (
            "owner_key_id",
            format!("ALTER TABLE `{table}` ADD COLUMN `owner_key_id` VARCHAR(128) NULL"),
        ),
        (
            "expose_meta",
            format!("ALTER TABLE `{table}` ADD COLUMN `expose_meta` BOOLEAN NOT NULL DEFAULT TRUE"),
        ),
        (
            "require_read_sig",
            format!(
                "ALTER TABLE `{table}` ADD COLUMN `require_read_sig` BOOLEAN NOT NULL DEFAULT FALSE"
            ),
        ),
        (
            "revision",
            format!(
                "ALTER TABLE `{table}` ADD COLUMN `revision` BIGINT UNSIGNED NOT NULL DEFAULT 1"
            ),
        ),
        (
            "is_fixed",
            format!("ALTER TABLE `{table}` ADD COLUMN `is_fixed` BOOLEAN NOT NULL DEFAULT FALSE"),
        ),
    ]
}

#[allow(dead_code)]
pub(crate) fn mysql_create_expires_index_sql(table: &str) -> String {
    format!("ALTER TABLE `{table}` ADD INDEX `idx_expires_at` (`expires_at`)")
}

#[allow(dead_code)]
pub(crate) fn postgres_select_sql(table: &str) -> String {
    format!(
        "SELECT format, scale, options, created_at, expires_at, watermarked, watermark_text, owner_key_id, expose_meta, require_read_sig, revision, is_fixed
         FROM {table}
         WHERE short_id = $1 AND (expires_at IS NULL OR expires_at > $2)
         LIMIT 1"
    )
}

#[allow(dead_code)]
pub(crate) fn mysql_select_sql(table: &str) -> String {
    format!(
        "SELECT `format`, `scale`, `options`, `created_at`, `expires_at`, `watermarked`, `watermark_text`, `owner_key_id`, `expose_meta`, `require_read_sig`, `revision`, `is_fixed`
         FROM `{table}`
         WHERE `short_id` = ? AND (`expires_at` IS NULL OR `expires_at` > ?)
         LIMIT 1"
    )
}

#[allow(dead_code)]
pub(crate) fn postgres_purge_expired_sql(table: &str) -> String {
    format!("DELETE FROM {table} WHERE expires_at IS NOT NULL AND expires_at <= $1")
}

#[allow(dead_code)]
pub(crate) fn mysql_purge_expired_sql(table: &str) -> String {
    format!("DELETE FROM `{table}` WHERE `expires_at` IS NOT NULL AND `expires_at` <= ?")
}

enum SqlPool {
    #[cfg(feature = "postgres-store")]
    Postgres(PgPool),
    #[cfg(feature = "mysql-store")]
    MySql(MySqlPool),
}

pub struct SqlxStore {
    pool: SqlPool,
    table_name: String,
    dialect: SqlDialect,
}

impl SqlxStore {
    pub async fn connect(dialect: SqlDialect, cfg: &DatabaseConfig) -> Result<Self, String> {
        validate_sql_identifier(&cfg.table_name)?;
        let acquire_timeout = Duration::from_secs(cfg.acquire_timeout.max(1));

        match dialect {
            SqlDialect::Postgres => {
                #[cfg(feature = "postgres-store")]
                {
                    let pool = PgPoolOptions::new()
                        .max_connections(cfg.max_connections)
                        .min_connections(cfg.min_connections)
                        .acquire_timeout(acquire_timeout)
                        .connect(&cfg.url)
                        .await
                        .map_err(|e| format!("failed to connect to PostgreSQL: {e}"))?;

                    if cfg.auto_migrate {
                        let ddl = postgres_create_table_sql(&cfg.table_name);
                        sqlx::query(AssertSqlSafe(ddl))
                            .execute(&pool)
                            .await
                            .map_err(|e| format!("failed to initialize PostgreSQL table: {e}"))?;
                        for alter_sql in postgres_alter_column_sqls(&cfg.table_name) {
                            sqlx::query(AssertSqlSafe(alter_sql))
                                .execute(&pool)
                                .await
                                .map_err(|e| format!("failed to migrate PostgreSQL table: {e}"))?;
                        }
                    } else {
                        sqlx::query("SELECT 1")
                            .execute(&pool)
                            .await
                            .map_err(|e| format!("PostgreSQL connectivity check failed: {e}"))?;
                    }

                    Ok(Self {
                        pool: SqlPool::Postgres(pool),
                        table_name: cfg.table_name.clone(),
                        dialect,
                    })
                }
                #[cfg(not(feature = "postgres-store"))]
                {
                    let _ = acquire_timeout;
                    Err("PostgreSQL store requested, but binary was compiled without the `postgres-store` feature".to_string())
                }
            }
            SqlDialect::MySql => {
                #[cfg(feature = "mysql-store")]
                {
                    let pool = MySqlPoolOptions::new()
                        .max_connections(cfg.max_connections)
                        .min_connections(cfg.min_connections)
                        .acquire_timeout(acquire_timeout)
                        .connect(&cfg.url)
                        .await
                        .map_err(|e| format!("failed to connect to MySQL: {e}"))?;

                    if cfg.auto_migrate {
                        let ddl = mysql_create_table_sql(&cfg.table_name);
                        sqlx::query(AssertSqlSafe(ddl))
                            .execute(&pool)
                            .await
                            .map_err(|e| format!("failed to initialize MySQL table: {e}"))?;
                        for (col_name, alter_sql) in mysql_alter_column_specs(&cfg.table_name) {
                            let exists: (i64,) = sqlx::query_as(
                                "SELECT COUNT(*) FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND COLUMN_NAME = ?",
                            )
                            .bind(&cfg.table_name)
                            .bind(col_name)
                            .fetch_one(&pool)
                            .await
                            .map_err(|e| format!("failed to inspect MySQL schema for `{col_name}`: {e}"))?;
                            if exists.0 == 0 {
                                sqlx::query(AssertSqlSafe(alter_sql))
                                    .execute(&pool)
                                    .await
                                    .map_err(|e| {
                                        format!("failed to migrate MySQL column `{col_name}`: {e}")
                                    })?;
                            }
                        }
                        let idx_exists: (i64,) = sqlx::query_as(
                            "SELECT COUNT(*) FROM INFORMATION_SCHEMA.STATISTICS WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ? AND INDEX_NAME = 'idx_expires_at'",
                        )
                        .bind(&cfg.table_name)
                        .fetch_one(&pool)
                        .await
                        .map_err(|e| format!("failed to inspect MySQL expires_at index: {e}"))?;
                        if idx_exists.0 == 0 {
                            let idx_sql = mysql_create_expires_index_sql(&cfg.table_name);
                            sqlx::query(AssertSqlSafe(idx_sql))
                                .execute(&pool)
                                .await
                                .map_err(|e| {
                                    format!("failed to create MySQL expires_at index: {e}")
                                })?;
                        }
                    } else {
                        sqlx::query("SELECT 1")
                            .execute(&pool)
                            .await
                            .map_err(|e| format!("MySQL connectivity check failed: {e}"))?;
                    }

                    Ok(Self {
                        pool: SqlPool::MySql(pool),
                        table_name: cfg.table_name.clone(),
                        dialect,
                    })
                }
                #[cfg(not(feature = "mysql-store"))]
                {
                    let _ = acquire_timeout;
                    Err("MySQL store requested, but binary was compiled without the `mysql-store` feature".to_string())
                }
            }
        }
    }
}

impl ShortLinkStore for SqlxStore {
    fn backend_name(&self) -> &'static str {
        match self.dialect {
            SqlDialect::Postgres => "postgres",
            SqlDialect::MySql => "mysql",
        }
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
        Box::pin(async move {
            let created_ts =
                Timestamp::from_second(record.created_at).unwrap_or_else(|_| Timestamp::now());
            let created_dt = OffsetDateTime::from_unix_timestamp(created_ts.as_second())
                .unwrap_or(OffsetDateTime::UNIX_EPOCH);
            let expires_dt = record
                .expires_at
                .and_then(|ts| OffsetDateTime::from_unix_timestamp(ts).ok());

            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "INSERT INTO {} (short_id, format, scale, options, created_at, expires_at, watermarked, watermark_text, owner_key_id, expose_meta, require_read_sig, revision, is_fixed)
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                         ON CONFLICT (short_id) DO NOTHING",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(id)
                        .bind(&record.format)
                        .bind(record.scale)
                        .bind(Json(&record.options))
                        .bind(created_dt)
                        .bind(expires_dt)
                        .bind(record.watermarked)
                        .bind(record.watermark_text.as_deref())
                        .bind(record.owner_key_id.as_deref())
                        .bind(record.expose_meta)
                        .bind(record.require_read_sig)
                        .bind(i64::try_from(record.revision.max(1)).unwrap_or(i64::MAX))
                        .bind(record.is_fixed)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL short-link insert failed: {e}"))?;
                    Ok(res.rows_affected() == 1)
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "INSERT INTO `{}` (`short_id`, `format`, `scale`, `options`, `created_at`, `expires_at`, `watermarked`, `watermark_text`, `owner_key_id`, `expose_meta`, `require_read_sig`, `revision`, `is_fixed`)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                        self.table_name
                    );
                    let created_naive =
                        PrimitiveDateTime::new(created_dt.date(), created_dt.time());
                    let expires_naive =
                        expires_dt.map(|dt| PrimitiveDateTime::new(dt.date(), dt.time()));
                    match sqlx::query(AssertSqlSafe(sql))
                        .bind(id)
                        .bind(&record.format)
                        .bind(record.scale)
                        .bind(Json(&record.options))
                        .bind(created_naive)
                        .bind(expires_naive)
                        .bind(record.watermarked)
                        .bind(record.watermark_text.as_deref())
                        .bind(record.owner_key_id.as_deref())
                        .bind(record.expose_meta)
                        .bind(record.require_read_sig)
                        .bind(record.revision.max(1))
                        .bind(record.is_fixed)
                        .execute(pool)
                        .await
                    {
                        Ok(_) => Ok(true),
                        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
                            Ok(false)
                        }
                        Err(e) => Err(format!("MySQL short-link insert failed: {e}")),
                    }
                }
            }
        })
    }

    fn upsert<'a>(
        &'a self,
        id: &'a str,
        record: &'a ShortLinkRecord,
        owner_key_id: &'a str,
        _ttl: Option<Duration>,
    ) -> StoreFuture<'a, Result<UpsertOutcome, String>> {
        Box::pin(async move {
            let now_secs = Timestamp::now().as_second();
            let now_dt =
                OffsetDateTime::from_unix_timestamp(now_secs).unwrap_or(OffsetDateTime::UNIX_EPOCH);
            let created_ts =
                Timestamp::from_second(record.created_at).unwrap_or_else(|_| Timestamp::now());
            let created_dt = OffsetDateTime::from_unix_timestamp(created_ts.as_second())
                .unwrap_or(OffsetDateTime::UNIX_EPOCH);
            let expires_dt = record
                .expires_at
                .and_then(|ts| OffsetDateTime::from_unix_timestamp(ts).ok());

            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let t = &self.table_name;
                    let sql = format!(
                        "INSERT INTO {t} (short_id, format, scale, options, created_at, expires_at, watermarked, watermark_text, owner_key_id, expose_meta, require_read_sig, revision, is_fixed)
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 1, TRUE)
                         ON CONFLICT (short_id) DO UPDATE SET
                             format = EXCLUDED.format,
                             scale = EXCLUDED.scale,
                             options = EXCLUDED.options,
                             created_at = EXCLUDED.created_at,
                             expires_at = EXCLUDED.expires_at,
                             watermarked = EXCLUDED.watermarked,
                             watermark_text = EXCLUDED.watermark_text,
                             owner_key_id = EXCLUDED.owner_key_id,
                             expose_meta = EXCLUDED.expose_meta,
                             require_read_sig = EXCLUDED.require_read_sig,
                             revision = CASE WHEN {t}.expires_at IS NOT NULL AND {t}.expires_at <= $12 THEN 1 ELSE {t}.revision + 1 END,
                             is_fixed = TRUE
                         WHERE ({t}.expires_at IS NOT NULL AND {t}.expires_at <= $12)
                            OR ({t}.owner_key_id IS NOT NULL AND {t}.owner_key_id = $9)
                         RETURNING revision"
                    );
                    let row: Option<(i64,)> = sqlx::query_as(AssertSqlSafe(sql))
                        .bind(id)
                        .bind(&record.format)
                        .bind(record.scale)
                        .bind(Json(&record.options))
                        .bind(created_dt)
                        .bind(expires_dt)
                        .bind(record.watermarked)
                        .bind(record.watermark_text.as_deref())
                        .bind(owner_key_id)
                        .bind(record.expose_meta)
                        .bind(record.require_read_sig)
                        .bind(now_dt)
                        .fetch_optional(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL short-link upsert failed: {e}"))?;
                    match row {
                        None => Ok(UpsertOutcome::Forbidden),
                        Some((1,)) => Ok(UpsertOutcome::Created { revision: 1 }),
                        Some((rev,)) => Ok(UpsertOutcome::Updated {
                            revision: rev.max(2) as u64,
                        }),
                    }
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let t = &self.table_name;
                    let created_naive =
                        PrimitiveDateTime::new(created_dt.date(), created_dt.time());
                    let expires_naive =
                        expires_dt.map(|dt| PrimitiveDateTime::new(dt.date(), dt.time()));
                    let mut tx = pool
                        .begin()
                        .await
                        .map_err(|e| format!("MySQL short-link upsert tx begin failed: {e}"))?;
                    let select_sql = format!(
                        "SELECT `owner_key_id`, `expires_at`, `revision` FROM `{t}` WHERE `short_id` = ? FOR UPDATE"
                    );
                    #[allow(clippy::type_complexity)]
                    let existing: Option<(
                        Option<String>,
                        Option<PrimitiveDateTime>,
                        u64,
                    )> = sqlx::query_as(AssertSqlSafe(select_sql))
                        .bind(id)
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(|e| format!("MySQL short-link upsert lock failed: {e}"))?;

                    match existing {
                        None => {
                            let insert_sql = format!(
                                "INSERT INTO `{t}` (`short_id`, `format`, `scale`, `options`, `created_at`, `expires_at`, `watermarked`, `watermark_text`, `owner_key_id`, `expose_meta`, `require_read_sig`, `revision`, `is_fixed`)
                                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, TRUE)"
                            );
                            sqlx::query(AssertSqlSafe(insert_sql))
                                .bind(id)
                                .bind(&record.format)
                                .bind(record.scale)
                                .bind(Json(&record.options))
                                .bind(created_naive)
                                .bind(expires_naive)
                                .bind(record.watermarked)
                                .bind(record.watermark_text.as_deref())
                                .bind(owner_key_id)
                                .bind(record.expose_meta)
                                .bind(record.require_read_sig)
                                .execute(&mut *tx)
                                .await
                                .map_err(|e| {
                                    format!("MySQL short-link upsert insert failed: {e}")
                                })?;
                            tx.commit().await.map_err(|e| {
                                format!("MySQL short-link upsert commit failed: {e}")
                            })?;
                            Ok(UpsertOutcome::Created { revision: 1 })
                        }
                        Some((existing_owner, existing_exp, existing_rev)) => {
                            let is_expired = existing_exp
                                .is_some_and(|dt| dt.assume_utc().unix_timestamp() <= now_secs);
                            if !is_expired {
                                let owner_ok = existing_owner.as_deref().is_some_and(|owner| {
                                    crate::pro_key::constant_time_eq(
                                        owner.as_bytes(),
                                        owner_key_id.as_bytes(),
                                    )
                                });
                                if !owner_ok {
                                    return Ok(UpsertOutcome::Forbidden);
                                }
                            }
                            let (next_rev, outcome) = if is_expired {
                                (1u64, UpsertOutcome::Created { revision: 1 })
                            } else {
                                let rev = existing_rev.saturating_add(1).max(2);
                                (rev, UpsertOutcome::Updated { revision: rev })
                            };
                            let update_sql = format!(
                                "UPDATE `{t}`
                                 SET `format` = ?, `scale` = ?, `options` = ?, `created_at` = ?, `expires_at` = ?, `watermarked` = ?, `watermark_text` = ?, `owner_key_id` = ?, `expose_meta` = ?, `require_read_sig` = ?, `revision` = ?, `is_fixed` = TRUE
                                 WHERE `short_id` = ?"
                            );
                            sqlx::query(AssertSqlSafe(update_sql))
                                .bind(&record.format)
                                .bind(record.scale)
                                .bind(Json(&record.options))
                                .bind(created_naive)
                                .bind(expires_naive)
                                .bind(record.watermarked)
                                .bind(record.watermark_text.as_deref())
                                .bind(owner_key_id)
                                .bind(record.expose_meta)
                                .bind(record.require_read_sig)
                                .bind(next_rev)
                                .bind(id)
                                .execute(&mut *tx)
                                .await
                                .map_err(|e| {
                                    format!("MySQL short-link upsert update failed: {e}")
                                })?;
                            tx.commit().await.map_err(|e| {
                                format!("MySQL short-link upsert commit failed: {e}")
                            })?;
                            Ok(outcome)
                        }
                    }
                }
            }
        })
    }

    fn get<'a>(&'a self, id: &'a str) -> StoreFuture<'a, Result<Option<ShortLinkRecord>, String>> {
        Box::pin(async move {
            let now_dt = OffsetDateTime::from_unix_timestamp(Timestamp::now().as_second())
                .unwrap_or(OffsetDateTime::UNIX_EPOCH);
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = postgres_select_sql(&self.table_name);
                    #[allow(clippy::type_complexity)]
                    let row: Option<(
                        String,
                        f32,
                        Json<Value>,
                        OffsetDateTime,
                        Option<OffsetDateTime>,
                        bool,
                        Option<String>,
                        Option<String>,
                        bool,
                        bool,
                        i64,
                        bool,
                    )> = sqlx::query_as(AssertSqlSafe(sql))
                        .bind(id)
                        .bind(now_dt)
                        .fetch_optional(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL short-link query failed: {e}"))?;
                    Ok(row.map(
                        |(
                            format,
                            scale,
                            options,
                            created_at,
                            expires_at,
                            watermarked,
                            watermark_text,
                            owner_key_id,
                            expose_meta,
                            require_read_sig,
                            revision,
                            is_fixed,
                        )| ShortLinkRecord {
                            revision: revision.max(1) as u64,
                            format,
                            scale,
                            options: options.0,
                            created_at: created_at.unix_timestamp(),
                            expires_at: expires_at.map(|dt| dt.unix_timestamp()),
                            watermarked,
                            watermark_text,
                            owner_key_id,
                            expose_meta,
                            require_read_sig,
                            is_fixed,
                        },
                    ))
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = mysql_select_sql(&self.table_name);
                    let now_naive = PrimitiveDateTime::new(now_dt.date(), now_dt.time());
                    #[allow(clippy::type_complexity)]
                    let row: Option<(
                        String,
                        f32,
                        Json<Value>,
                        PrimitiveDateTime,
                        Option<PrimitiveDateTime>,
                        bool,
                        Option<String>,
                        Option<String>,
                        bool,
                        bool,
                        u64,
                        bool,
                    )> = sqlx::query_as(AssertSqlSafe(sql))
                        .bind(id)
                        .bind(now_naive)
                        .fetch_optional(pool)
                        .await
                        .map_err(|e| format!("MySQL short-link query failed: {e}"))?;
                    Ok(row.map(
                        |(
                            format,
                            scale,
                            options,
                            created_at,
                            expires_at,
                            watermarked,
                            watermark_text,
                            owner_key_id,
                            expose_meta,
                            require_read_sig,
                            revision,
                            is_fixed,
                        )| ShortLinkRecord {
                            revision: revision.max(1),
                            format,
                            scale,
                            options: options.0,
                            created_at: created_at.assume_utc().unix_timestamp(),
                            expires_at: expires_at.map(|dt| dt.assume_utc().unix_timestamp()),
                            watermarked,
                            watermark_text,
                            owner_key_id,
                            expose_meta,
                            require_read_sig,
                            is_fixed,
                        },
                    ))
                }
            }
        })
    }

    fn purge_expired<'a>(&'a self) -> StoreFuture<'a, Result<u64, String>> {
        Box::pin(async move {
            let now_dt = OffsetDateTime::from_unix_timestamp(Timestamp::now().as_second())
                .unwrap_or(OffsetDateTime::UNIX_EPOCH);
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = postgres_purge_expired_sql(&self.table_name);
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(now_dt)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL short-link purge failed: {e}"))?;
                    Ok(res.rows_affected())
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = mysql_purge_expired_sql(&self.table_name);
                    let now_naive = PrimitiveDateTime::new(now_dt.date(), now_dt.time());
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(now_naive)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("MySQL short-link purge failed: {e}"))?;
                    Ok(res.rows_affected())
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_sql_identifier_accepts_valid_and_rejects_unsafe() {
        assert!(validate_sql_identifier("chart_short_links").is_ok());
        assert!(validate_sql_identifier("_links_v2").is_ok());
        assert!(validate_sql_identifier("").is_err());
        assert!(validate_sql_identifier("123bad").is_err());
        assert!(validate_sql_identifier("bad-name").is_err());
        assert!(validate_sql_identifier("bad; DROP TABLE users").is_err());
        let too_long = "a".repeat(65);
        assert!(validate_sql_identifier(&too_long).is_err());
    }

    #[test]
    fn ddl_builders_emit_expected_surrogate_pk_and_unique_short_id() {
        let pg = postgres_create_table_sql("chart_short_links");
        assert!(pg.contains("CREATE TABLE IF NOT EXISTS chart_short_links"));
        assert!(pg.contains("id BIGSERIAL PRIMARY KEY"));
        assert!(pg.contains("short_id VARCHAR(64) NOT NULL UNIQUE"));
        assert!(pg.contains("options JSONB NOT NULL"));
        assert!(pg.contains("created_at TIMESTAMPTZ NOT NULL"));
        assert!(pg.contains("expires_at TIMESTAMPTZ NULL"));
        assert!(pg.contains("watermarked BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(pg.contains("watermark_text VARCHAR(128) NULL"));
        assert!(pg.contains("owner_key_id VARCHAR(128) NULL"));
        assert!(pg.contains("expose_meta BOOLEAN NOT NULL DEFAULT TRUE"));
        assert!(pg.contains("require_read_sig BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(pg.contains("revision BIGINT NOT NULL DEFAULT 1"));
        assert!(pg.contains("is_fixed BOOLEAN NOT NULL DEFAULT FALSE"));

        let pg_alters = postgres_alter_column_sqls("chart_short_links");
        assert_eq!(pg_alters.len(), 9);
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS expires_at"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS watermarked"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS watermark_text"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS owner_key_id"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS expose_meta"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS require_read_sig"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS revision"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("ADD COLUMN IF NOT EXISTS is_fixed"))
        );
        assert!(
            pg_alters
                .iter()
                .any(|s| s.contains("CREATE INDEX IF NOT EXISTS idx_chart_short_links_expires_at"))
        );

        let pg_sel = postgres_select_sql("chart_short_links");
        assert!(pg_sel.contains("expires_at IS NULL OR expires_at > $2"));
        assert!(pg_sel.contains("require_read_sig"));
        assert!(pg_sel.contains("watermark_text"));
        assert!(pg_sel.contains("revision, is_fixed"));
        assert_eq!(
            postgres_purge_expired_sql("chart_short_links"),
            "DELETE FROM chart_short_links WHERE expires_at IS NOT NULL AND expires_at <= $1"
        );

        let my = mysql_create_table_sql("chart_short_links");
        assert!(my.contains("CREATE TABLE IF NOT EXISTS `chart_short_links`"));
        assert!(my.contains("`id` BIGINT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY"));
        assert!(my.contains("`short_id` VARCHAR(64) NOT NULL"));
        assert!(my.contains("UNIQUE KEY `uk_short_id` (`short_id`)"));
        assert!(my.contains("`options` JSON NOT NULL"));
        assert!(my.contains("`created_at` DATETIME NOT NULL"));
        assert!(my.contains("`expires_at` DATETIME NULL"));
        assert!(my.contains("`watermarked` BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(my.contains("`watermark_text` VARCHAR(128) NULL"));
        assert!(my.contains("`owner_key_id` VARCHAR(128) NULL"));
        assert!(my.contains("`expose_meta` BOOLEAN NOT NULL DEFAULT TRUE"));
        assert!(my.contains("`require_read_sig` BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(my.contains("`revision` BIGINT UNSIGNED NOT NULL DEFAULT 1"));
        assert!(my.contains("`is_fixed` BOOLEAN NOT NULL DEFAULT FALSE"));

        let my_alters = mysql_alter_column_specs("chart_short_links");
        assert_eq!(my_alters.len(), 8);
        assert_eq!(my_alters[0].0, "expires_at");
        assert!(
            my_alters[0]
                .1
                .contains("ADD COLUMN `expires_at` DATETIME NULL")
        );
        assert!(
            mysql_create_expires_index_sql("chart_short_links")
                .contains("ADD INDEX `idx_expires_at`")
        );

        let my_sel = mysql_select_sql("chart_short_links");
        assert!(my_sel.contains("`expires_at` IS NULL OR `expires_at` > ?"));
        assert!(my_sel.contains("`require_read_sig`"));
        assert!(my_sel.contains("`watermark_text`"));
        assert!(my_sel.contains("`revision`, `is_fixed`"));
        assert_eq!(
            mysql_purge_expired_sql("chart_short_links"),
            "DELETE FROM `chart_short_links` WHERE `expires_at` IS NOT NULL AND `expires_at` <= ?"
        );
    }
}
