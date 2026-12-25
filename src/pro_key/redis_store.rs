use crate::config::RedisConfig;
use crate::pro_key::{ProKeyFuture, ProKeyRecord, ProKeyStore};
use crate::short_link::redis_store::parse_redis_endpoints;

#[derive(Clone)]
enum RedisConn {
    Single(redis::aio::ConnectionManager),
    Cluster(redis::cluster_async::ClusterConnection),
}

pub struct RedisProKeyStore {
    conn: RedisConn,
    key_prefix: String,
    is_cluster: bool,
}

fn pro_key_prefix(redis_prefix: &str) -> String {
    if redis_prefix == "charts:short_link:" {
        "charts:pro_key:".to_string()
    } else if let Some(prefix) = redis_prefix.strip_suffix("short_link:") {
        format!("{prefix}pro_key:")
    } else {
        format!("{redis_prefix}pro_key:")
    }
}

impl RedisProKeyStore {
    pub async fn connect(cfg: &RedisConfig) -> Result<Self, String> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (urls, is_cluster) = parse_redis_endpoints(cfg)?;

        let conn = if is_cluster {
            let client = redis::cluster::ClusterClient::new(urls)
                .map_err(|e| format!("invalid Redis cluster URL: {e}"))?;
            let mut cluster_conn = client
                .get_async_connection()
                .await
                .map_err(|e| format!("failed to connect to Redis cluster: {e}"))?;
            let _: String = redis::cmd("PING")
                .query_async(&mut cluster_conn)
                .await
                .map_err(|e| format!("Redis cluster PING failed: {e}"))?;
            RedisConn::Cluster(cluster_conn)
        } else {
            let client = redis::Client::open(urls[0].as_str())
                .map_err(|e| format!("invalid Redis URL: {e}"))?;
            let mut manager = redis::aio::ConnectionManager::new(client)
                .await
                .map_err(|e| format!("failed to connect to Redis: {e}"))?;
            let _: String = redis::cmd("PING")
                .query_async(&mut manager)
                .await
                .map_err(|e| format!("Redis PING failed: {e}"))?;
            RedisConn::Single(manager)
        };

        Ok(Self {
            conn,
            key_prefix: pro_key_prefix(&cfg.key_prefix),
            is_cluster,
        })
    }

    fn prefixed_key(&self, key_id: &str) -> String {
        format!("{}{key_id}", self.key_prefix)
    }

    async fn query_set(&self, cmd: &redis::Cmd) -> Result<Option<String>, String> {
        match &self.conn {
            RedisConn::Single(conn) => {
                let mut c = conn.clone();
                cmd.query_async(&mut c)
                    .await
                    .map_err(|e| format!("Redis pro-key SET failed: {e}"))
            }
            RedisConn::Cluster(conn) => {
                let mut c = conn.clone();
                cmd.query_async(&mut c)
                    .await
                    .map_err(|e| format!("Redis cluster pro-key SET failed: {e}"))
            }
        }
    }

    async fn query_get(&self, cmd: &redis::Cmd) -> Result<Option<Vec<u8>>, String> {
        match &self.conn {
            RedisConn::Single(conn) => {
                let mut c = conn.clone();
                cmd.query_async(&mut c)
                    .await
                    .map_err(|e| format!("Redis pro-key GET failed: {e}"))
            }
            RedisConn::Cluster(conn) => {
                let mut c = conn.clone();
                cmd.query_async(&mut c)
                    .await
                    .map_err(|e| format!("Redis cluster pro-key GET failed: {e}"))
            }
        }
    }

    async fn set_record(&self, key_id: &str, record: &ProKeyRecord) -> Result<(), String> {
        let key = self.prefixed_key(key_id);
        let payload = serde_json::to_vec(record)
            .map_err(|e| format!("failed to serialize pro-key record: {e}"))?;
        let mut cmd = redis::cmd("SET");
        cmd.arg(&key).arg(payload);
        self.query_set(&cmd).await?;
        Ok(())
    }
}

impl ProKeyStore for RedisProKeyStore {
    fn backend_name(&self) -> &'static str {
        if self.is_cluster {
            "redis-cluster"
        } else {
            "redis"
        }
    }

    fn insert<'a>(&'a self, record: &'a ProKeyRecord) -> ProKeyFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let key = self.prefixed_key(&record.key_id);
            let payload = serde_json::to_vec(record)
                .map_err(|e| format!("failed to serialize pro-key record: {e}"))?;
            let mut cmd = redis::cmd("SET");
            cmd.arg(&key).arg(payload).arg("NX");
            let reply = self.query_set(&cmd).await?;
            Ok(reply.is_some())
        })
    }

    fn get<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            let key = self.prefixed_key(key_id);
            let mut cmd = redis::cmd("GET");
            cmd.arg(&key);
            let Some(bytes) = self.query_get(&cmd).await? else {
                return Ok(None);
            };
            let record: ProKeyRecord = serde_json::from_slice(&bytes)
                .map_err(|e| format!("failed to deserialize pro-key record: {e}"))?;
            Ok(Some(record))
        })
    }

    fn extend<'a>(
        &'a self,
        key_id: &'a str,
        duration_secs: i64,
        now: i64,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            let Some(mut record) = self.get(key_id).await? else {
                return Ok(None);
            };
            record.expires_at = record.expires_at.max(now).saturating_add(duration_secs);
            self.set_record(key_id, &record).await?;
            Ok(Some(record))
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
            if let Some(mut record) = self.get(key_id).await? {
                record.expires_at = record.expires_at.max(now).saturating_add(duration_secs);
                record.revoked = false;
                if !label.is_empty() {
                    record.label = label.to_string();
                }
                self.set_record(key_id, &record).await?;
                return Ok((record, false));
            }
            let record = ProKeyRecord {
                key_id: key_id.to_string(),
                expires_at: now.saturating_add(duration_secs),
                label: label.to_string(),
                revoked: false,
                created_at: now,
            };
            self.set_record(key_id, &record).await?;
            Ok((record, true))
        })
    }

    fn revoke<'a>(
        &'a self,
        key_id: &'a str,
    ) -> ProKeyFuture<'a, Result<Option<ProKeyRecord>, String>> {
        Box::pin(async move {
            let Some(mut record) = self.get(key_id).await? else {
                return Ok(None);
            };
            record.revoked = true;
            self.set_record(key_id, &record).await?;
            Ok(Some(record))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pro_key_prefix_avoids_short_link_namespace_collision() {
        assert_eq!(pro_key_prefix("charts:short_link:"), "charts:pro_key:");
        assert_eq!(pro_key_prefix("app:short_link:"), "app:pro_key:");
        assert_eq!(pro_key_prefix("custom:"), "custom:pro_key:");
    }
}
