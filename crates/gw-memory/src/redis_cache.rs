use std::sync::Arc;

use gw_vault::SecretRedactor;

use crate::domain::MemoryFuture;
use crate::error::MemoryError;

pub(crate) trait BlackboardRedisCache: Send + Sync {
    fn get_json<'a>(&'a self, key: &'a str) -> MemoryFuture<'a, Option<String>>;

    fn psetex_json<'a>(
        &'a self,
        key: &'a str,
        ttl_ms: u64,
        payload: &'a str,
    ) -> MemoryFuture<'a, ()>;

    fn del_keys<'a>(&'a self, keys: &'a [String]) -> MemoryFuture<'a, ()>;
}

#[derive(Clone)]
pub(crate) struct MultiplexedRedisCache {
    conn: redis::aio::MultiplexedConnection,
    redactor: Arc<SecretRedactor>,
}

impl MultiplexedRedisCache {
    pub async fn connect(
        redis_url: &str,
        redactor: Arc<SecretRedactor>,
    ) -> Result<Self, MemoryError> {
        let client = redis::Client::open(redis_url).map_err(|err| {
            let scrubbed = redactor.redact(&err.to_string());
            MemoryError::Redis(format!("invalid redis URL: {scrubbed}"))
        })?;
        let conn = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|err| {
                let scrubbed = redactor.redact(&err.to_string());
                MemoryError::Redis(format!("redis connection failed: {scrubbed}"))
            })?;
        Ok(Self { conn, redactor })
    }

    fn redis_err(redactor: &SecretRedactor, context: &str, err: &redis::RedisError) -> MemoryError {
        let scrubbed_ctx = redactor.redact(context);
        let scrubbed_err = redactor.redact(&err.to_string());
        MemoryError::Redis(format!("{scrubbed_ctx}: {scrubbed_err}"))
    }
}

impl BlackboardRedisCache for MultiplexedRedisCache {
    fn get_json<'a>(&'a self, key: &'a str) -> MemoryFuture<'a, Option<String>> {
        let mut conn = self.conn.clone();
        let redactor = Arc::clone(&self.redactor);
        Box::pin(async move {
            redis::cmd("GET")
                .arg(key)
                .query_async(&mut conn)
                .await
                .map_err(|err| {
                    Self::redis_err(&redactor, &format!("redis GET '{key}' failed"), &err)
                })
        })
    }

    fn psetex_json<'a>(
        &'a self,
        key: &'a str,
        ttl_ms: u64,
        payload: &'a str,
    ) -> MemoryFuture<'a, ()> {
        let mut conn = self.conn.clone();
        let redactor = Arc::clone(&self.redactor);
        Box::pin(async move {
            let _: () = redis::cmd("PSETEX")
                .arg(key)
                .arg(ttl_ms)
                .arg(payload)
                .query_async(&mut conn)
                .await
                .map_err(|err| {
                    Self::redis_err(&redactor, &format!("redis PSETEX '{key}' failed"), &err)
                })?;
            Ok(())
        })
    }

    fn del_keys<'a>(&'a self, keys: &'a [String]) -> MemoryFuture<'a, ()> {
        let mut conn = self.conn.clone();
        let redactor = Arc::clone(&self.redactor);
        Box::pin(async move {
            if keys.is_empty() {
                return Ok(());
            }
            let mut cmd = redis::cmd("DEL");
            for key in keys {
                cmd.arg(key);
            }
            let _: u64 = cmd
                .query_async(&mut conn)
                .await
                .map_err(|err| Self::redis_err(&redactor, "redis DEL failed", &err))?;
            Ok(())
        })
    }
}
