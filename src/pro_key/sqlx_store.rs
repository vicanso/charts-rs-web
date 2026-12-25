use std::time::Duration;

use sqlx::AssertSqlSafe;
#[cfg(feature = "mysql-store")]
use sqlx::MySqlPool;
#[cfg(feature = "postgres-store")]
use sqlx::PgPool;
#[cfg(feature = "mysql-store")]
use sqlx::mysql::MySqlPoolOptions;
#[cfg(feature = "postgres-store")]
use sqlx::postgres::PgPoolOptions;

use crate::config::DatabaseConfig;
use crate::pro_key::{ProKeyFuture, ProKeyRecord, ProKeyStore};
use crate::short_link::SqlDialect;
use crate::short_link::sqlx_store::validate_sql_identifier;

pub(crate) const PRO_KEYS_TABLE_NAME: &str = "chart_pro_keys";

#[allow(dead_code)]
pub(crate) fn postgres_create_pro_keys_table_sql(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (
            key_id VARCHAR(64) PRIMARY KEY,
            expires_at BIGINT NOT NULL,
            label VARCHAR(255) NOT NULL DEFAULT '',
            revoked BOOLEAN NOT NULL DEFAULT FALSE,
            created_at BIGINT NOT NULL
        )"
    )
}

#[allow(dead_code)]
pub(crate) fn mysql_create_pro_keys_table_sql(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{table}` (
            `key_id` VARCHAR(64) NOT NULL PRIMARY KEY,
            `expires_at` BIGINT NOT NULL,
            `label` VARCHAR(255) NOT NULL DEFAULT '',
            `revoked` BOOLEAN NOT NULL DEFAULT FALSE,
            `created_at` BIGINT NOT NULL
        ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4"
    )
}

enum SqlPool {
    #[cfg(feature = "postgres-store")]
    Postgres(PgPool),
    #[cfg(feature = "mysql-store")]
    MySql(MySqlPool),
}

pub struct SqlxProKeyStore {
    pool: SqlPool,
    table_name: String,
    dialect: SqlDialect,
}

impl SqlxProKeyStore {
    pub async fn connect(dialect: SqlDialect, cfg: &DatabaseConfig) -> Result<Self, String> {
        validate_sql_identifier(PRO_KEYS_TABLE_NAME)?;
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
                        let ddl = postgres_create_pro_keys_table_sql(PRO_KEYS_TABLE_NAME);
                        sqlx::query(AssertSqlSafe(ddl))
                            .execute(&pool)
                            .await
                            .map_err(|e| {
                                format!("failed to initialize PostgreSQL pro-keys table: {e}")
                            })?;
                    }

                    Ok(Self {
                        pool: SqlPool::Postgres(pool),
                        table_name: PRO_KEYS_TABLE_NAME.to_string(),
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
                        let ddl = mysql_create_pro_keys_table_sql(PRO_KEYS_TABLE_NAME);
                        sqlx::query(AssertSqlSafe(ddl))
                            .execute(&pool)
                            .await
                            .map_err(|e| {
                                format!("failed to initialize MySQL pro-keys table: {e}")
                            })?;
                    }

                    Ok(Self {
                        pool: SqlPool::MySql(pool),
                        table_name: PRO_KEYS_TABLE_NAME.to_string(),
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

impl ProKeyStore for SqlxProKeyStore {
    fn backend_name(&self) -> &'static str {
        match self.dialect {
            SqlDialect::Postgres => "postgres",
            SqlDialect::MySql => "mysql",
        }
    }

    fn insert<'a>(&'a self, record: &'a ProKeyRecord) -> ProKeyFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "INSERT INTO {} (key_id, expires_at, label, revoked, created_at)
                         VALUES ($1, $2, $3, $4, $5)
                         ON CONFLICT (key_id) DO NOTHING",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(&record.key_id)
                        .bind(record.expires_at)
                        .bind(&record.label)
                        .bind(record.revoked)
                        .bind(record.created_at)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL pro-key insert failed: {e}"))?;
                    Ok(res.rows_affected() == 1)
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "INSERT INTO `{}` (`key_id`, `expires_at`, `label`, `revoked`, `created_at`)
                         VALUES (?, ?, ?, ?, ?)",
                        self.table_name
                    );
                    match sqlx::query(AssertSqlSafe(sql))
                        .bind(&record.key_id)
                        .bind(record.expires_at)
                        .bind(&record.label)
                        .bind(record.revoked)
                        .bind(record.created_at)
                        .execute(pool)
                        .await
                    {
                        Ok(_) => Ok(true),
                        Err(sqlx::Error::Database(db_err)) if db_err.is_unique_violation() => {
                            Ok(false)
                        }
                        Err(e) => Err(format!("MySQL pro-key insert failed: {e}")),
                    }
                }
            }
        })
    }

    fn get<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "SELECT key_id, expires_at, label, revoked, created_at
                         FROM {}
                         WHERE key_id = $1
                         LIMIT 1",
                        self.table_name
                    );
                    let row: Option<(String, i64, String, bool, i64)> =
                        sqlx::query_as(AssertSqlSafe(sql))
                            .bind(key_id)
                            .fetch_optional(pool)
                            .await
                            .map_err(|e| format!("PostgreSQL pro-key query failed: {e}"))?;
                    Ok(row.map(
                        |(key_id, expires_at, label, revoked, created_at)| ProKeyRecord {
                            key_id,
                            expires_at,
                            label,
                            revoked,
                            created_at,
                        },
                    ))
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "SELECT `key_id`, `expires_at`, `label`, `revoked`, `created_at`
                         FROM `{}`
                         WHERE `key_id` = ?
                         LIMIT 1",
                        self.table_name
                    );
                    let row: Option<(String, i64, String, bool, i64)> =
                        sqlx::query_as(AssertSqlSafe(sql))
                            .bind(key_id)
                            .fetch_optional(pool)
                            .await
                            .map_err(|e| format!("MySQL pro-key query failed: {e}"))?;
                    Ok(row.map(
                        |(key_id, expires_at, label, revoked, created_at)| ProKeyRecord {
                            key_id,
                            expires_at,
                            label,
                            revoked,
                            created_at,
                        },
                    ))
                }
            }
        })
    }

    fn extend<'a>(
        &'a self,
        key_id: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "UPDATE {}
                         SET expires_at = GREATEST(expires_at, $2) + $3
                         WHERE key_id = $1",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(key_id)
                        .bind(now)
                        .bind(duration_secs)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL pro-key extend failed: {e}"))?;
                    if res.rows_affected() == 0 {
                        return Ok(None);
                    }
                    self.get(key_id).await
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "UPDATE `{}`
                         SET `expires_at` = GREATEST(`expires_at`, ?) + ?
                         WHERE `key_id` = ?",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(now)
                        .bind(duration_secs)
                        .bind(key_id)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("MySQL pro-key extend failed: {e}"))?;
                    if res.rows_affected() == 0 {
                        return Ok(None);
                    }
                    self.get(key_id).await
                }
            }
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
            let new_record = ProKeyRecord {
                key_id: key_id.to_string(),
                expires_at: now.saturating_add(duration_secs),
                label: label.to_string(),
                revoked: false,
                created_at: now,
            };
            if self.insert(&new_record).await? {
                return Ok((new_record, true));
            }
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "UPDATE {}
                         SET expires_at = GREATEST(expires_at, $2) + $3,
                             revoked = FALSE,
                             label = CASE WHEN $4 <> '' THEN $4 ELSE label END
                         WHERE key_id = $1",
                        self.table_name
                    );
                    sqlx::query(AssertSqlSafe(sql))
                        .bind(key_id)
                        .bind(now)
                        .bind(duration_secs)
                        .bind(label)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL pro-key upsert_extend failed: {e}"))?;
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "UPDATE `{}`
                         SET `expires_at` = GREATEST(`expires_at`, ?) + ?,
                             `revoked` = FALSE,
                             `label` = CASE WHEN ? <> '' THEN ? ELSE `label` END
                         WHERE `key_id` = ?",
                        self.table_name
                    );
                    sqlx::query(AssertSqlSafe(sql))
                        .bind(now)
                        .bind(duration_secs)
                        .bind(label)
                        .bind(label)
                        .bind(key_id)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("MySQL pro-key upsert_extend failed: {e}"))?;
                }
            }
            let updated = self
                .get(key_id)
                .await?
                .ok_or_else(|| "pro-key record disappeared during upsert".to_string())?;
            Ok((updated, false))
        })
    }

    fn revoke<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            match &self.pool {
                #[cfg(feature = "postgres-store")]
                SqlPool::Postgres(pool) => {
                    let sql = format!(
                        "UPDATE {} SET revoked = TRUE WHERE key_id = $1",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(key_id)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("PostgreSQL pro-key revoke failed: {e}"))?;
                    if res.rows_affected() == 0 {
                        return Ok(None);
                    }
                    self.get(key_id).await
                }
                #[cfg(feature = "mysql-store")]
                SqlPool::MySql(pool) => {
                    let sql = format!(
                        "UPDATE `{}` SET `revoked` = TRUE WHERE `key_id` = ?",
                        self.table_name
                    );
                    let res = sqlx::query(AssertSqlSafe(sql))
                        .bind(key_id)
                        .execute(pool)
                        .await
                        .map_err(|e| format!("MySQL pro-key revoke failed: {e}"))?;
                    if res.rows_affected() == 0 {
                        return Ok(None);
                    }
                    self.get(key_id).await
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pro_keys_ddl_builders_match_schema() {
        let pg = postgres_create_pro_keys_table_sql(PRO_KEYS_TABLE_NAME);
        assert!(pg.contains("CREATE TABLE IF NOT EXISTS chart_pro_keys"));
        assert!(pg.contains("key_id VARCHAR(64) PRIMARY KEY"));
        assert!(pg.contains("expires_at BIGINT NOT NULL"));
        assert!(pg.contains("label VARCHAR(255) NOT NULL DEFAULT ''"));
        assert!(pg.contains("revoked BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(pg.contains("created_at BIGINT NOT NULL"));

        let my = mysql_create_pro_keys_table_sql(PRO_KEYS_TABLE_NAME);
        assert!(my.contains("CREATE TABLE IF NOT EXISTS `chart_pro_keys`"));
        assert!(my.contains("`key_id` VARCHAR(64) NOT NULL PRIMARY KEY"));
        assert!(my.contains("`expires_at` BIGINT NOT NULL"));
        assert!(my.contains("`revoked` BOOLEAN NOT NULL DEFAULT FALSE"));
        assert!(my.contains("`created_at` BIGINT NOT NULL"));
    }
}
